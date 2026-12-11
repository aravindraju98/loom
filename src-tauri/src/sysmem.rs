//! Free GPU and system memory, for the load dialog's "will it fit" estimate.
use serde::Serialize;

#[derive(Serialize, Default, Debug, Clone)]
pub struct MemInfo {
    /// the GPU with the most dedicated memory; empty when unknown
    pub gpu: String,
    /// dedicated VRAM, bytes (0 = unknown)
    pub vram_total: u64,
    /// what a new load can use, bytes: what Windows lets an app use now (its budget; other apps' use is already taken
    /// off) plus what the running engine holds, since loading a model stops that engine first
    pub vram_free: u64,
    pub ram_total: u64,
    /// what a new load can use: available RAM plus the running engine's
    pub ram_free: u64,
    /// of the free amounts above, how much the running engine holds now (0 = no engine running)
    pub engine_vram: u64,
    pub engine_ram: u64,
    /// physical CPU cores and logical processors (0 = unknown)
    pub cpu_cores: u32,
    pub cpu_threads: u32,
}

/// The GPU's identity in Windows' "GPU Process Memory" counters: `luid_0x<high>_0x<low>`.
#[cfg(windows)]
fn luid_tag(high: i32, low: u32) -> String {
    format!("luid_0x{:08x}_0x{:08x}", high as u32, low)
}

/// A process and all its descendants (PolyStrata: python → strata-poly).
#[cfg(windows)]
fn process_tree(root: u32) -> Vec<u32> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
    let mut pairs = vec![];
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return vec![root] };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        if Process32FirstW(snap, &mut e).is_ok() {
            loop {
                pairs.push((e.th32ProcessID, e.th32ParentProcessID));
                if Process32NextW(snap, &mut e).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    descendants(root, &pairs)
}

/// `root` and every process below it, from (pid, parent pid) pairs.
fn descendants(root: u32, pairs: &[(u32, u32)]) -> Vec<u32> {
    let mut out = vec![root];
    let mut i = 0;
    while i < out.len() {
        let p = out[i];
        for &(c, parent) in pairs {
            if parent == p && c != p && !out.contains(&c) {
                out.push(c);
            }
        }
        i += 1;
    }
    out
}

/// RAM the processes hold (working sets: what returns to the free and standby lists when they exit).
#[cfg(windows)]
fn ram_of(pids: &[u32]) -> u64 {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    let mut sum = 0u64;
    for &pid in pids {
        unsafe {
            let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { continue };
            let mut c = PROCESS_MEMORY_COUNTERS { cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32, ..Default::default() };
            if GetProcessMemoryInfo(h, &mut c, c.cb).is_ok() {
                sum += c.WorkingSetSize as u64;
            }
            let _ = CloseHandle(h);
        }
    }
    sum
}

/// The instances of a wildcard performance counter and their values, instance names in lower case (empty when the
/// counter can't be read). Windows' GPU memory counters: the numbers Task Manager shows.
#[cfg(windows)]
fn counter(path: windows::core::PCWSTR) -> Vec<(String, u64)> {
    use windows::Win32::System::Performance::{
        PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_LARGE,
        PDH_HCOUNTER, PDH_HQUERY,
    };
    let mut out = vec![];
    unsafe {
        let mut q = PDH_HQUERY::default();
        if PdhOpenQueryW(None, 0, &mut q) != 0 {
            return out;
        }
        let mut c = PDH_HCOUNTER::default();
        if PdhAddEnglishCounterW(q, path, 0, &mut c) == 0 && PdhCollectQueryData(q) == 0 {
            let (mut size, mut count) = (0u32, 0u32);
            let _ = PdhGetFormattedCounterArrayW(c, PDH_FMT_LARGE, &mut size, &mut count, None);
            if size > 0 {
                // u64 items keep the buffer aligned for the counter structs
                let mut buf = vec![0u64; (size as usize).div_ceil(8)];
                let items = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
                if PdhGetFormattedCounterArrayW(c, PDH_FMT_LARGE, &mut size, &mut count, Some(items)) == 0 {
                    for it in std::slice::from_raw_parts(items, count as usize) {
                        out.push((it.szName.to_string().unwrap_or_default().to_lowercase(), it.FmtValue.Anonymous.largeValue.max(0) as u64));
                    }
                }
            }
        }
        let _ = PdhCloseQuery(q);
    }
    out
}

/// Dedicated VRAM the processes hold on the GPU `luid`. 0 when the counters can't be read.
#[cfg(windows)]
fn vram_of(pids: &[u32], luid: &str) -> u64 {
    counter(windows::core::w!("\\GPU Process Memory(*)\\Dedicated Usage"))
        .into_iter()
        .filter(|(name, _)| name.contains(luid) && pid_of_instance(name).is_some_and(|p| pids.contains(&p)))
        .map(|(_, v)| v)
        .sum()
}

/// Dedicated VRAM in use on the GPU `luid` by every program; None when the counter can't be read.
#[cfg(windows)]
fn vram_used(luid: &str) -> Option<u64> {
    let all = counter(windows::core::w!("\\GPU Adapter Memory(*)\\Dedicated Usage"));
    let mine: Vec<u64> = all.into_iter().filter(|(name, _)| name.contains(luid)).map(|(_, v)| v).collect();
    (!mine.is_empty()).then(|| mine.into_iter().sum())
}

/// "pid_1234_luid_0x…_phys_0" → 1234
fn pid_of_instance(name: &str) -> Option<u32> {
    name.strip_prefix("pid_")?.split('_').next()?.parse().ok()
}

#[cfg(windows)]
fn gpu() -> Option<(String, u64, u64, String)> {
    use windows::core::Interface;
    use windows::Win32::Graphics::Dxgi::*;
    unsafe {
        let f: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let mut best: Option<(IDXGIAdapter1, DXGI_ADAPTER_DESC1)> = None;
        let mut i = 0;
        while let Ok(a) = f.EnumAdapters1(i) {
            i += 1;
            let Ok(d) = a.GetDesc1() else { continue };
            if d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                continue;
            }
            if best.as_ref().is_none_or(|(_, b)| d.DedicatedVideoMemory > b.DedicatedVideoMemory) {
                best = Some((a, d));
            }
        }
        let (a, d) = best?;
        let name = String::from_utf16_lossy(&d.Description).trim_end_matches('\0').trim().to_string();
        let total = d.DedicatedVideoMemory as u64;
        let mut free = 0;
        if let Ok(a3) = a.cast::<IDXGIAdapter3>() {
            let mut m = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
            if a3.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut m).is_ok() {
                free = m.Budget.saturating_sub(m.CurrentUsage);
            }
        }
        Some((name, total, free, luid_tag(d.AdapterLuid.HighPart, d.AdapterLuid.LowPart)))
    }
}

#[cfg(windows)]
fn ram() -> (u64, u64) {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    unsafe {
        if GlobalMemoryStatusEx(&mut m).is_ok() {
            return (m.ullTotalPhys, m.ullAvailPhys);
        }
    }
    (0, 0)
}

/// Physical cores (one SYSTEM_LOGICAL_PROCESSOR_INFORMATION entry with RelationProcessorCore per core).
#[cfg(windows)]
fn physical_cores() -> u32 {
    use windows::Win32::System::SystemInformation::{GetLogicalProcessorInformation, RelationProcessorCore, SYSTEM_LOGICAL_PROCESSOR_INFORMATION};
    let item = std::mem::size_of::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION>();
    let mut len = 0u32;
    unsafe {
        let _ = GetLogicalProcessorInformation(None, &mut len);
        if len == 0 {
            return 0;
        }
        let mut buf = vec![SYSTEM_LOGICAL_PROCESSOR_INFORMATION::default(); len as usize / item + 1];
        if GetLogicalProcessorInformation(Some(buf.as_mut_ptr()), &mut len).is_err() {
            return 0;
        }
        buf.truncate(len as usize / item);
        buf.iter().filter(|e| e.Relationship == RelationProcessorCore).count() as u32
    }
}

#[cfg(not(windows))]
fn physical_cores() -> u32 {
    0
}

#[cfg(not(windows))]
fn gpu() -> Option<(String, u64, u64, String)> {
    None
}
#[cfg(not(windows))]
fn ram() -> (u64, u64) {
    (0, 0)
}
#[cfg(not(windows))]
fn process_tree(root: u32) -> Vec<u32> {
    vec![root]
}
#[cfg(not(windows))]
fn ram_of(_: &[u32]) -> u64 {
    0
}
#[cfg(not(windows))]
fn vram_of(_: &[u32], _: &str) -> u64 {
    0
}
#[cfg(not(windows))]
fn vram_used(_: &str) -> Option<u64> {
    None
}

/// Free memory; with `engine_pid`, what that engine (and its children) holds counts as free too.
pub fn read(engine_pid: Option<u32>) -> MemInfo {
    let (ram_total, ram_free) = ram();
    let (gpu, vram_total, budget_free, luid) = gpu().unwrap_or_default();
    // Windows' budget for this app hardly counts what other programs hold (16 of 17 GB "free" with 6.5 GB in use):
    // what the whole card uses, as Task Manager shows it, is the better measure where it can be read
    let vram_free = match (luid.is_empty(), vram_used(&luid)) {
        (false, Some(used)) if vram_total > 0 => {
            let by_use = vram_total.saturating_sub(used);
            if budget_free > 0 {
                budget_free.min(by_use)
            } else {
                by_use
            }
        }
        _ => budget_free,
    };
    let cpu_threads = std::thread::available_parallelism().map(|n| n.get() as u32).unwrap_or(0);
    let cpu_cores = match physical_cores() {
        0 => cpu_threads,
        n => n,
    };
    let (engine_vram, engine_ram) = match engine_pid {
        Some(pid) => {
            let tree = process_tree(pid);
            (if luid.is_empty() { 0 } else { vram_of(&tree, &luid) }, ram_of(&tree))
        }
        None => (0, 0),
    };
    let add = |free: u64, held: u64, total: u64| if total > 0 { (free + held).min(total) } else { free + held };
    MemInfo {
        gpu,
        vram_total,
        vram_free: add(vram_free, engine_vram, vram_total),
        ram_total,
        ram_free: add(ram_free, engine_ram, ram_total),
        engine_vram,
        engine_ram,
        cpu_cores,
        cpu_threads,
    }
}

#[tauri::command]
pub async fn mem_info(eng: tauri::State<'_, crate::engine::Engine>) -> Result<MemInfo, String> {
    let pid = eng.running_pid().await;
    Ok(tauri::async_runtime::spawn_blocking(move || read(pid)).await.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_memory() {
        let m = read(None);
        println!("{m:?}");
        assert_eq!((m.engine_vram, m.engine_ram), (0, 0));
        if cfg!(windows) {
            assert!(m.ram_total > 0 && m.ram_free <= m.ram_total);
            assert!(m.cpu_cores > 0 && m.cpu_cores <= m.cpu_threads);
            // a running process (this test) counts its RAM back as free, within the total
            let me = read(Some(std::process::id()));
            println!("with this process: {me:?}");
            assert!(me.engine_ram > 0 && me.ram_free <= me.ram_total);
        }
    }

    #[test]
    /// Against a process using the GPU: `SYSMEM_PID=<pid> cargo test engine_memory -- --nocapture`
    fn engine_memory() {
        let Some(pid) = std::env::var("SYSMEM_PID").ok().and_then(|p| p.parse().ok()) else {
            eprintln!("skipped: set SYSMEM_PID to a process that uses the GPU");
            return;
        };
        let m = read(Some(pid));
        println!("{m:?}");
        // protected system processes (dwm) don't give their RAM; the engines are this app's own children
        assert!(m.engine_vram > 0, "{m:?}");
    }

    #[test]
    fn finds_child_processes() {
        // python (10) runs strata-poly (11), which runs a helper (12); 20 is unrelated
        let pairs = [(10, 1), (11, 10), (12, 11), (20, 1), (1, 0)];
        assert_eq!(descendants(10, &pairs), vec![10, 11, 12]);
        assert_eq!(pid_of_instance("pid_15672_luid_0x00000000_0x0000d1f2_phys_0"), Some(15672));
        assert_eq!(pid_of_instance("_total"), None);
    }
}
