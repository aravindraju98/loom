//! Pictures a tool returned (a browser tool through MCP), kept as files beside the chats, not inside them: in the
//! project's `.harness/shots/<chat>`, or in the app's data folder when there is no project folder.
//!
//! The tool message only records the file name (`ui.shots`). When a request is built, the newest `KEEP`
//! pictures are loaded and sent as a user message placed right after the tool results they belong to; older
//! ones are left out. That message exists only in the request: it is never added to the conversation, so it is
//! never saved, never re-sent from a reloaded chat as a stale picture, and costs nothing once it falls out of
//! the newest two. Deleting a chat deletes its pictures; old ones are swept at start.
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// How many of the newest pictures go back to the model.
pub const KEEP: usize = 2;
/// A picture larger than this is not kept (a full-page screenshot of a long page can be very big).
const MAX_BYTES: usize = 8 * 1024 * 1024;

fn root() -> PathBuf {
    if cfg!(test) {
        // unit tests must not write into the user's data folder
        return std::env::temp_dir().join(format!("harness-shots-test-{}", std::process::id()));
    }
    crate::store::data_dir().join("shots")
}

fn safe(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(80).collect()
}

/// A project's own store of pictures; None without a project folder.
fn project_root(ws: &Path) -> Option<PathBuf> {
    (!ws.as_os_str().is_empty() && ws.is_dir()).then(|| ws.join(".harness").join("shots"))
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn encode_b64(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { ALPHABET[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { ALPHABET[n as usize & 63] as char } else { '=' });
    }
    out
}

/// Standard base64 (padding optional, whitespace ignored); None when anything else is in it.
pub fn decode_b64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for b in s.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b'\r' | b'\n' | b' ' | b'\t' => continue,
            _ => return None,
        };
        acc = acc << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

fn ext_of(mime: &str) -> &'static str {
    match mime.to_ascii_lowercase().as_str() {
        "image/jpeg" | "image/jpg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        _ => "png",
    }
}

fn mime_of(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or("") {
        "jpg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        _ => "image/png",
    }
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Keep a picture (base64 from the tool) for this chat; the file name to record on the tool message.
pub fn save(ws: &Path, chat: &str, mime: &str, b64: &str) -> Result<String, String> {
    if safe(chat).is_empty() {
        return Err("no chat to keep the picture for".into());
    }
    let bytes = decode_b64(b64).filter(|b| !b.is_empty()).ok_or("the picture data is not valid base64")?;
    if bytes.len() > MAX_BYTES {
        return Err(format!("the picture is {} MB; the limit is {} MB", bytes.len() / 1_000_000, MAX_BYTES / 1_000_000));
    }
    // a project that cannot be written (read-only) falls back to the app's folder
    let base = project_root(ws).filter(|d| crate::util::private_dir(d).is_ok()).unwrap_or_else(root);
    let dir = base.join(safe(chat));
    std::fs::create_dir_all(&dir).map_err(|e| format!("could not keep the picture: {e}"))?;
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let name = format!("{ms}-{}.{}", COUNTER.fetch_add(1, Ordering::SeqCst), ext_of(mime));
    std::fs::write(dir.join(&name), bytes).map_err(|e| format!("could not keep the picture: {e}"))?;
    Ok(name)
}

/// The picture as a data URL, for the request. None when the file is gone.
pub fn data_url(ws: &Path, chat: &str, name: &str) -> Option<String> {
    if name.is_empty() || name.contains(['/', '\\']) || name.contains("..") {
        return None;
    }
    let bytes = project_root(ws).into_iter().chain([root()]).find_map(|d| std::fs::read(d.join(safe(chat)).join(name)).ok())?;
    Some(format!("data:{};base64,{}", mime_of(name), encode_b64(&bytes)))
}

/// Forget a deleted chat's pictures. `ws`: the project the chat belongs to.
pub fn delete_chat(ws: &Path, chat: &str) {
    if !safe(chat).is_empty() {
        for d in project_root(ws).into_iter().chain([root()]) {
            let _ = std::fs::remove_dir_all(d.join(safe(chat)));
        }
    }
}

/// Remove pictures older than `days` (and folders left empty): a chat nobody opens does not keep them forever.
pub fn sweep(days: u64, projects: &[PathBuf]) {
    for d in projects.iter().filter_map(|p| project_root(p)).chain([root()]) {
        sweep_in(&d, days * 86_400);
    }
}

fn sweep_in(root: &std::path::Path, max_age_secs: u64) {
    let limit = std::time::Duration::from_secs(max_age_secs);
    let Ok(chats) = std::fs::read_dir(root) else { return };
    for c in chats.flatten() {
        let dir = c.path();
        if let Ok(files) = std::fs::read_dir(&dir) {
            for f in files.flatten() {
                let old = f.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > limit);
                if old {
                    let _ = std::fs::remove_file(f.path());
                }
            }
        }
        let _ = std::fs::remove_dir(&dir); // only succeeds when empty
    }
}

/// The messages as the request sends them: after each run of tool results that returned pictures among the newest
/// `KEEP`, one user message carrying those pictures. `msgs` is not changed and the extra messages are not stored.
/// Without a model that reads pictures nothing is added.
pub fn inject(msgs: &[Value], ws: &Path, chat: &str, vision: bool) -> Vec<Value> {
    if !vision {
        return msgs.to_vec();
    }
    let all: Vec<(usize, &str)> = msgs
        .iter()
        .enumerate()
        .filter(|(_, m)| m["role"] == "tool")
        .flat_map(|(i, m)| m["ui"]["shots"].as_array().into_iter().flatten().filter_map(Value::as_str).map(move |s| (i, s)))
        .collect();
    let newest: Vec<(usize, &str)> = all[all.len().saturating_sub(KEEP)..].to_vec();
    if newest.is_empty() {
        return msgs.to_vec();
    }
    let mut out = Vec::with_capacity(msgs.len() + 1);
    let mut group: Vec<(String, String)> = vec![]; // (tool name, data url) of the tool run being passed
    for (i, m) in msgs.iter().enumerate() {
        out.push(m.clone());
        if m["role"] != "tool" {
            continue;
        }
        for (_, name) in newest.iter().filter(|(at, _)| *at == i) {
            if let Some(url) = data_url(ws, chat, name) {
                group.push((m["name"].as_str().unwrap_or("tool").to_string(), url));
            }
        }
        if msgs.get(i + 1).is_none_or(|n| n["role"] != "tool") && !group.is_empty() {
            let from: Vec<&str> = group.iter().map(|(n, _)| n.as_str()).collect();
            let what = if group.len() == 1 { "the picture" } else { "the pictures" };
            let urls: Vec<String> = group.iter().map(|(_, u)| u.clone()).collect();
            out.push(json!({"role":"user","content":format!("[Here is {what} that {} returned.]", from[0]),"ui":{"images":urls,"transient":true}}));
            group.clear();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(id: &str, shots: &[&str]) -> Value {
        json!({"role":"tool","tool_call_id":id,"name":"mcp_call","content":"ok","ui":{"ok":true,"shots":shots}})
    }

    #[test]
    fn base64_round_trips_and_rejects_garbage() {
        for data in [&b""[..], b"a", b"ab", b"abc", b"\x89PNG\r\n\x1a\n\0\xff"] {
            assert_eq!(decode_b64(&encode_b64(data)).unwrap(), data);
        }
        assert_eq!(decode_b64("aGk=\n").unwrap(), b"hi");
        assert_eq!(decode_b64("aGk").unwrap(), b"hi");
        assert!(decode_b64("a*b").is_none());
    }

    #[test]
    fn a_picture_is_kept_as_a_file_and_read_back() {
        let chat = "shots-a";
        let name = save(Path::new(""), chat, "image/png", &encode_b64(b"\x89PNGdata")).unwrap();
        assert!(name.ends_with(".png"));
        let url = data_url(Path::new(""), chat, &name).unwrap();
        assert!(url.starts_with("data:image/png;base64,"));
        assert_eq!(decode_b64(url.split(',').nth(1).unwrap()).unwrap(), b"\x89PNGdata");
        // a name that points outside the chat's folder reads nothing
        assert!(data_url(Path::new(""), chat, "../x.png").is_none());
        assert!(save(Path::new(""), chat, "image/png", "!!").is_err());
        delete_chat(Path::new(""), chat);
        assert!(data_url(Path::new(""), chat, &name).is_none());
    }

    #[test]
    fn only_the_newest_pictures_go_back_and_after_their_tool_run() {
        let chat = "shots-b";
        let names: Vec<String> = (0..3).map(|i| save(Path::new(""), chat, "image/jpeg", &encode_b64(&[i as u8; 8])).unwrap()).collect();
        let msgs = vec![
            json!({"role":"user","content":"look"}),
            tool("1", &[&names[0]]),
            tool("2", &[&names[1]]),
            json!({"role":"assistant","content":"hm"}),
            tool("3", &[&names[2]]),
            json!({"role":"assistant","content":"done"}),
        ];
        let sent = inject(&msgs, Path::new(""), chat, true);
        assert_eq!(msgs.len(), 6, "the conversation itself is untouched");
        let users: Vec<usize> = sent.iter().enumerate().filter(|(_, m)| m["ui"]["transient"] == true).map(|(i, _)| i).collect();
        // the oldest picture (names[0]) is dropped; names[1] follows tool 2's run, names[2] follows tool 3
        assert_eq!(users.len(), 2);
        assert_eq!(sent[users[0] - 1]["tool_call_id"], "2");
        assert_eq!(sent[users[1] - 1]["tool_call_id"], "3");
        assert_eq!(sent[users[0]]["ui"]["images"].as_array().unwrap().len(), 1);
        assert!(sent[users[0]]["ui"]["images"][0].as_str().unwrap().starts_with("data:image/jpeg;base64,"));
        // tool results of one assistant turn stay together: the picture message comes after the last of them
        let two = vec![json!({"role":"assistant","content":""}), tool("a", &[&names[0]]), tool("b", &[&names[1]]), json!({"role":"assistant","content":"x"})];
        let s = inject(&two, Path::new(""), chat, true);
        assert_eq!(s.len(), 5);
        assert_eq!(s[3]["ui"]["images"].as_array().unwrap().len(), 2);
        assert_eq!(s[2]["tool_call_id"], "b");
        delete_chat(Path::new(""), chat);
    }

    #[test]
    fn nothing_is_added_without_vision_or_when_a_file_is_gone() {
        let chat = "shots-c";
        let n = save(Path::new(""), chat, "image/png", &encode_b64(b"x")).unwrap();
        let msgs = vec![tool("1", &[&n])];
        assert_eq!(inject(&msgs, Path::new(""), chat, false).len(), 1);
        delete_chat(Path::new(""), chat);
        assert_eq!(inject(&msgs, Path::new(""), chat, true).len(), 1, "a deleted file is skipped, not an error");
        assert_eq!(inject(&[json!({"role":"user","content":"hi"})], Path::new(""), chat, true).len(), 1);
    }

    #[test]
    fn old_pictures_are_swept_and_fresh_ones_stay() {
        // its own folder: the other tests share the real one and run at the same time
        let dir = std::env::temp_dir().join(format!("harness-shots-sweep-{}", std::process::id()));
        let chat = dir.join("c1");
        std::fs::create_dir_all(&chat).unwrap();
        std::fs::write(chat.join("a.png"), b"x").unwrap();
        sweep_in(&dir, 7 * 86_400);
        assert!(chat.join("a.png").exists(), "a fresh picture stays");
        std::thread::sleep(std::time::Duration::from_millis(1100));
        sweep_in(&dir, 1);
        assert!(!chat.join("a.png").exists() && !chat.exists(), "an old picture and its empty folder go");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_projects_pictures_live_in_its_harness_folder() {
        let ws = std::env::temp_dir().join(format!("harness shots ws {}", std::process::id()));
        std::fs::create_dir_all(&ws).unwrap();
        let old = save(Path::new(""), "shots-p", "image/png", &encode_b64(b"old")).unwrap();
        let name = save(&ws, "shots-p", "image/png", &encode_b64(b"new")).unwrap();
        let dir = ws.join(".harness").join("shots");
        assert!(dir.join("shots-p").join(&name).is_file() && dir.join(".gitignore").is_file());
        assert!(data_url(&ws, "shots-p", &name).is_some());
        assert!(data_url(&ws, "shots-p", &old).is_some(), "pictures kept by an earlier version are still found");
        delete_chat(&ws, "shots-p");
        assert!(!dir.join("shots-p").exists() && data_url(&ws, "shots-p", &old).is_none());
        let _ = std::fs::remove_dir_all(&ws);
    }
}
