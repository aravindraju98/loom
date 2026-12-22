//! Minimal GGUF header reader: pulls a few metadata keys without loading tensors.
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

#[derive(Debug, Default, Clone)]
pub struct GgufInfo {
    pub arch: String,
    pub name: String,
    pub file_type: Option<u32>,
    pub ctx_train: Option<u64>,
    pub expert_count: Option<u64>,
    /// experts used per token (MoE), as trained
    pub expert_used: Option<u64>,
    /// attention shape, for estimating the KV cache size
    pub kv: KvShape,
}

/// What the KV cache size depends on. 0 = not in the file.
#[derive(Debug, Default, Clone, Copy, PartialEq, serde::Serialize)]
pub struct KvShape {
    pub layers: u64,
    pub heads: u64,
    pub kv_heads: u64,
    pub embd: u64,
    pub key_len: u64,
    pub value_len: u64,
    /// hybrid models (Qwen3.5/3.6 MoE…): only every n-th layer has a KV cache
    pub full_attn_every: u64,
    /// When the file lists sliding-window layers or a layer loop: how many layer runs keep a cache of the whole
    /// context, and how many keep only the last `swa_window` tokens (looped layers count once per run). Both 0 = use
    /// `layers` / `full_attn_every`.
    pub full_apps: u64,
    pub swa_apps: u64,
    pub swa_window: u64,
    /// head sizes of the sliding-window layers when they differ (0 = key_len / value_len)
    pub swa_key_len: u64,
    pub swa_value_len: u64,
}

/// Per-layer facts read before the shape is worked out.
#[derive(Default)]
struct LayerFacts {
    /// true = a sliding-window layer
    swa_pattern: Vec<bool>,
    loop_start: u64,
    loop_end: u64,
    loop_count: u64,
}

impl KvShape {
    /// Count the layer runs with a full and a windowed cache when the file says enough for it.
    fn finish(&mut self, f: &LayerFacts) {
        let looped = f.loop_count > 1 && f.loop_end > f.loop_start;
        let windowed = !f.swa_pattern.is_empty() && self.swa_window > 0;
        if self.layers == 0 || (!looped && !windowed) {
            return;
        }
        let (mut full, mut swa) = (0, 0);
        for i in 0..self.layers {
            let runs = if looped && (f.loop_start..f.loop_end).contains(&i) { f.loop_count } else { 1 };
            if windowed && f.swa_pattern.get(i as usize).copied().unwrap_or(false) {
                swa += runs;
            } else if self.full_attn_every <= 1 || (i + 1) % self.full_attn_every == 0 {
                full += runs;
            }
        }
        self.full_apps = full;
        self.swa_apps = swa;
    }
}

// the UI computes this too (memfit.ts kvBytes); the prompt cache on disk (kvdisk.rs) uses it to weigh reading a saved
// cache against reading the prompt again
impl KvShape {
    /// Bytes of KV cache per token of context at `bytes_k` / `bytes_v` per element (f16 = 2, q8_0 ≈ 1.06).
    pub fn bytes_per_token(&self, bytes_k: f64, bytes_v: f64) -> f64 {
        let head_dim = self.embd.checked_div(self.heads).unwrap_or(0);
        let k = if self.key_len > 0 { self.key_len } else { head_dim };
        let v = if self.value_len > 0 { self.value_len } else { head_dim };
        let kv_heads = if self.kv_heads > 0 { self.kv_heads } else { self.heads };
        if self.full_apps + self.swa_apps > 0 {
            // per token of a long context (past the window): the windowed layers add nothing more
            return (self.full_apps * kv_heads) as f64 * (k as f64 * bytes_k + v as f64 * bytes_v);
        }
        let layers = if self.full_attn_every > 1 { self.layers / self.full_attn_every } else { self.layers };
        (layers * kv_heads) as f64 * (k as f64 * bytes_k + v as f64 * bytes_v)
    }
}

fn rd<const N: usize, R: Read>(r: &mut R) -> std::io::Result<[u8; N]> {
    let mut b = [0u8; N];
    r.read_exact(&mut b)?;
    Ok(b)
}
fn u32_<R: Read>(r: &mut R) -> std::io::Result<u32> {
    Ok(u32::from_le_bytes(rd(r)?))
}
fn u64_<R: Read>(r: &mut R) -> std::io::Result<u64> {
    Ok(u64::from_le_bytes(rd(r)?))
}
fn string<R: Read>(r: &mut R) -> std::io::Result<String> {
    let n = u64_(r)? as usize;
    if n > 1 << 24 {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "string too long"));
    }
    let mut v = vec![0u8; n];
    r.read_exact(&mut v)?;
    Ok(String::from_utf8_lossy(&v).into_owned())
}

#[derive(Debug)]
enum Val {
    U(u64),
    S(String),
    /// a list of whole numbers or bools (per-layer values); negative numbers are 0
    A(Vec<u64>),
    Other,
}

/// The largest per-layer list read (longer arrays are skipped).
const MAX_LIST: u64 = 1 << 16;

fn int_of<R: Read>(r: &mut R, t: u32) -> std::io::Result<Option<u64>> {
    Ok(Some(match t {
        0 | 7 => rd::<1, _>(r)?[0] as u64,
        1 => (rd::<1, _>(r)?[0] as i8).max(0) as u64,
        2 => u16::from_le_bytes(rd(r)?) as u64,
        3 => i16::from_le_bytes(rd(r)?).max(0) as u64,
        4 => u32_(r)? as u64,
        5 => i32::from_le_bytes(rd(r)?).max(0) as u64,
        10 => u64_(r)?,
        11 => i64::from_le_bytes(rd(r)?).max(0) as u64,
        _ => return Ok(None),
    }))
}

fn scalar_size(t: u32) -> Option<i64> {
    match t {
        0 | 1 | 7 => Some(1),
        2 | 3 => Some(2),
        4..=6 => Some(4),
        10..=12 => Some(8),
        _ => None,
    }
}

fn read_val<R: Read + Seek>(r: &mut R, t: u32) -> std::io::Result<Val> {
    Ok(match t {
        0 => Val::U(rd::<1, _>(r)?[0] as u64),
        2 => Val::U(u16::from_le_bytes(rd(r)?) as u64),
        4 => Val::U(u32_(r)? as u64),
        10 => Val::U(u64_(r)?),
        1 | 3 | 5 | 6 | 7 | 11 | 12 => {
            r.seek(SeekFrom::Current(scalar_size(t).unwrap()))?;
            Val::Other
        }
        8 => Val::S(string(r)?),
        9 => {
            let et = u32_(r)?;
            let n = u64_(r)?;
            if n <= MAX_LIST && !matches!(et, 6 | 12) && scalar_size(et).is_some() {
                let mut v = Vec::with_capacity(n as usize);
                for _ in 0..n {
                    v.push(int_of(r, et)?.unwrap_or(0));
                }
                return Ok(Val::A(v));
            }
            if let Some(sz) = scalar_size(et) {
                r.seek(SeekFrom::Current(sz * n as i64))?;
            } else if et == 8 {
                for _ in 0..n {
                    let l = u64_(r)?;
                    r.seek(SeekFrom::Current(l as i64))?;
                }
            } else {
                return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "nested array"));
            }
            Val::Other
        }
        _ => return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "bad type")),
    })
}

pub fn read_info(path: &Path) -> std::io::Result<GgufInfo> {
    let mut r = BufReader::with_capacity(1 << 16, File::open(path)?);
    if &rd::<4, _>(&mut r)? != b"GGUF" {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "not a GGUF file"));
    }
    let _ver = u32_(&mut r)?;
    let _tensors = u64_(&mut r)?;
    let kvs = u64_(&mut r)?;
    let mut info = GgufInfo::default();
    let mut ctx_key = String::new();
    let mut exp_key = String::new();
    let mut facts = LayerFacts::default();
    for _ in 0..kvs {
        let key = string(&mut r)?;
        // the tokenizer arrays (100k+ strings) come after every key we need; skipping them is what made scans slow
        if key.starts_with("tokenizer.") {
            break;
        }
        let t = u32_(&mut r)?;
        let v = read_val(&mut r, t)?;
        match (key.as_str(), v) {
            ("general.architecture", Val::S(s)) => {
                ctx_key = format!("{s}.context_length");
                exp_key = format!("{s}.expert_count");
                info.arch = s;
            }
            ("general.name", Val::S(s)) => info.name = s,
            ("general.file_type", Val::U(n)) => info.file_type = Some(n as u32),
            (k, Val::U(n)) if !ctx_key.is_empty() && k == ctx_key => info.ctx_train = Some(n),
            (k, Val::U(n)) if !exp_key.is_empty() && k == exp_key => info.expert_count = Some(n),
            (k, v) if !info.arch.is_empty() && k.len() > info.arch.len() + 1 && k.starts_with(info.arch.as_str()) && k.as_bytes()[info.arch.len()] == b'.' => {
                let field = &k[info.arch.len() + 1..];
                match (field, v) {
                    ("block_count", Val::U(n)) => info.kv.layers = n,
                    ("embedding_length", Val::U(n)) => info.kv.embd = n,
                    // per-layer head counts (Inkling 2, OpenELM…): the largest, so the estimate errs on the safe side
                    ("attention.head_count", Val::U(n)) => info.kv.heads = n,
                    ("attention.head_count", Val::A(a)) => info.kv.heads = a.into_iter().max().unwrap_or(0),
                    ("attention.head_count_kv", Val::U(n)) => info.kv.kv_heads = n,
                    ("attention.head_count_kv", Val::A(a)) => info.kv.kv_heads = a.into_iter().max().unwrap_or(0),
                    ("attention.key_length", Val::U(n)) => info.kv.key_len = n,
                    ("attention.value_length", Val::U(n)) => info.kv.value_len = n,
                    ("attention.key_length_swa", Val::U(n)) => info.kv.swa_key_len = n,
                    ("attention.value_length_swa", Val::U(n)) => info.kv.swa_value_len = n,
                    ("attention.sliding_window", Val::U(n)) => info.kv.swa_window = n,
                    ("attention.sliding_window_pattern", Val::A(a)) => facts.swa_pattern = a.into_iter().map(|x| x != 0).collect(),
                    ("loop.start", Val::U(n)) => facts.loop_start = n,
                    ("loop.end", Val::U(n)) => facts.loop_end = n,
                    ("loop.count", Val::U(n)) => facts.loop_count = n,
                    ("full_attention_interval", Val::U(n)) => info.kv.full_attn_every = n,
                    ("expert_used_count", Val::U(n)) => info.expert_used = Some(n),
                    _ => {}
                }
            }
            _ => {}
        }
    }
    info.kv.finish(&facts);
    Ok(info)
}

pub fn file_type_name(t: u32) -> Option<&'static str> {
    Some(match t {
        0 => "F32",
        1 => "F16",
        2 => "Q4_0",
        3 => "Q4_1",
        7 => "Q8_0",
        8 => "Q5_0",
        9 => "Q5_1",
        10 => "Q2_K",
        11 => "Q3_K_S",
        12 => "Q3_K_M",
        13 => "Q3_K_L",
        14 => "Q4_K_S",
        15 => "Q4_K_M",
        16 => "Q5_K_S",
        17 => "Q5_K_M",
        18 => "Q6_K",
        19 => "IQ2_XXS",
        20 => "IQ2_XS",
        21 => "Q2_K_S",
        22 => "IQ3_XS",
        23 => "IQ3_XXS",
        24 => "IQ1_S",
        25 => "IQ4_NL",
        26 => "IQ3_S",
        27 => "IQ3_M",
        28 => "IQ2_S",
        29 => "IQ2_M",
        30 => "IQ4_XS",
        31 => "IQ1_M",
        32 => "BF16",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    /// Against a real model: `GGUF_TEST_FILE=<file.gguf> cargo test reads_real_gguf -- --nocapture`
    fn reads_real_gguf() {
        let Ok(f) = std::env::var("GGUF_TEST_FILE") else {
            eprintln!("skipped: set GGUF_TEST_FILE to a .gguf file");
            return;
        };
        let p = Path::new(&f);
        let i = read_info(p).unwrap();
        println!("{i:?}");
        assert!(!i.arch.is_empty());
        assert!(i.ctx_train.unwrap_or(0) > 1000);
        assert!(i.kv.layers > 0 && i.kv.heads > 0, "{:?}", i.kv);
        let per_tok = i.kv.bytes_per_token(2.0, 2.0);
        println!("KV f16 per token: {per_tok} bytes, 32k ctx: {:.2} GiB", per_tok * 32768.0 / (1u64 << 30) as f64);
        assert!(per_tok > 1000.0 && per_tok < 2.0e6);
        if i.expert_count.unwrap_or(0) > 1 {
            assert!(i.expert_used.unwrap_or(0) > 0, "MoE without expert_used_count: {i:?}");
        }
    }

    #[test]
    fn kv_size_from_shape() {
        // Llama-3-8B: 32 layers, 8 KV heads of 128 → 128 KiB per token at f16
        let s = KvShape { layers: 32, heads: 32, kv_heads: 8, embd: 4096, ..Default::default() };
        assert_eq!(s.bytes_per_token(2.0, 2.0), 131072.0);
        // hybrid: a KV cache on every 4th layer only
        let h = KvShape { full_attn_every: 4, ..s };
        assert_eq!(h.bytes_per_token(2.0, 2.0), 32768.0);
    }

    #[test]
    fn counts_window_and_looped_layers() {
        // Inkling 2 Mini: 24 layers, every 6th full attention, the rest a 1024-token window; layers 6..18 run 3 times
        let mut s = KvShape { layers: 24, heads: 24, kv_heads: 8, key_len: 128, value_len: 128, swa_window: 1024, ..Default::default() };
        let f = LayerFacts { swa_pattern: (0..24).map(|i| (i + 1) % 6 != 0).collect(), loop_start: 6, loop_end: 18, loop_count: 3 };
        s.finish(&f);
        assert_eq!((s.full_apps, s.swa_apps), (8, 40));
        // only the full-attention runs grow with the context: 8 × 8 heads × 256 × 2 bytes
        assert_eq!(s.bytes_per_token(2.0, 2.0), 32768.0);
        // a plain model is left to the old count
        let mut p = KvShape { layers: 32, heads: 32, kv_heads: 8, embd: 4096, ..Default::default() };
        p.finish(&LayerFacts::default());
        assert_eq!((p.full_apps, p.swa_apps), (0, 0));
    }

    #[test]
    fn rejects_non_gguf() {
        let d = std::env::temp_dir().join("harness_not_gguf.bin");
        std::fs::write(&d, b"hello world, not gguf").unwrap();
        assert!(read_info(&d).is_err());
    }
}
