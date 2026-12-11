//! Processes the app starts end with the app.
//!
//! Every engine and MCP server is put in one Windows job object that is closed when this process ends, however it ends
//! (a crash, Task Manager, `tauri dev` restarting it): Windows then ends them and everything they started. Before, an
//! engine left behind kept its port and its VRAM, and the next load failed with "port already in use".
//! A child that asks to leave the job (PolyStrata's installer, which keeps going when the app is closed) may.
//!
//! Linux: not done yet (docs/LINUX_PORT.md, Stage 2). `adopt` does nothing and `port_owner` says nothing. Engines and
//! MCP servers are still ended on a normal exit (`kill_blocking`, through `platform::kill_tree`); background tasks
//! and anything left after a crash are not.

/// Is something already listening on this port on this computer?
pub fn port_busy(port: u16) -> bool {
    std::net::TcpStream::connect_timeout(&std::net::SocketAddr::from(([127, 0, 0, 1], port)), std::time::Duration::from_millis(300)).is_ok()
}

#[cfg(windows)]
pub use win::{adopt, port_owner};

#[cfg(not(windows))]
pub fn adopt(_pid: u32) {}

#[cfg(not(windows))]
pub fn port_owner(_port: u16) -> Option<(u32, String)> {
    None
}

#[cfg(windows)]
mod win {
    use std::sync::OnceLock;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_BREAKAWAY_OK, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE};

    pub(super) struct Job(pub(super) HANDLE);
    // the handle is only passed to thread-safe Win32 calls and never closed (it lives as long as the process)
    unsafe impl Send for Job {}
    unsafe impl Sync for Job {}

    pub(super) fn job() -> Option<&'static Job> {
        static JOB: OnceLock<Option<Job>> = OnceLock::new();
        JOB.get_or_init(|| unsafe {
            let h = CreateJobObjectW(None, None).ok()?;
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK;
            let size = std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
            if SetInformationJobObject(h, JobObjectExtendedLimitInformation, &info as *const _ as *const _, size).is_err() {
                let _ = CloseHandle(h);
                return None;
            }
            Some(Job(h))
        })
        .as_ref()
    }

    /// Tie a process the app just started to the app's lifetime. Processes it starts from then on are in the job too.
    pub fn adopt(pid: u32) {
        if pid == 0 {
            return;
        }
        let Some(j) = job() else { return };
        unsafe {
            if let Ok(p) = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, false, pid) {
                if let Err(e) = AssignProcessToJobObject(j.0, p) {
                    crate::log::write("warn", "app", &format!("process {pid} will not end with the app: {e}"), None, None);
                }
                let _ = CloseHandle(p);
            }
        }
    }

    /// The process listening on a local TCP port: (pid, program name), when Windows says.
    pub fn port_owner(port: u16) -> Option<(u32, String)> {
        use windows::Win32::NetworkManagement::IpHelper::{GetExtendedTcpTable, MIB_TCPROW_OWNER_PID, MIB_TCPTABLE_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER};
        use windows::Win32::Networking::WinSock::AF_INET;
        let mut size = 0u32;
        unsafe {
            let _ = GetExtendedTcpTable(None, &mut size, false, AF_INET.0 as u32, TCP_TABLE_OWNER_PID_LISTENER, 0);
            if size == 0 {
                return None;
            }
            let mut buf = vec![0u8; size as usize + 1024];
            size = buf.len() as u32;
            if GetExtendedTcpTable(Some(buf.as_mut_ptr() as *mut _), &mut size, false, AF_INET.0 as u32, TCP_TABLE_OWNER_PID_LISTENER, 0) != 0 {
                return None;
            }
            let table = &*(buf.as_ptr() as *const MIB_TCPTABLE_OWNER_PID);
            let rows: &[MIB_TCPROW_OWNER_PID] = std::slice::from_raw_parts(table.table.as_ptr(), table.dwNumEntries as usize);
            let row = rows.iter().find(|r| u16::from_be((r.dwLocalPort & 0xffff) as u16) == port)?;
            let pid = row.dwOwningPid;
            Some((pid, process_name(pid).unwrap_or_else(|| "a program".into())))
        }
    }

    /// A running process's program name (e.g. "python.exe").
    fn process_name(pid: u32) -> Option<String> {
        use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
            let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            let mut found = None;
            if Process32FirstW(snap, &mut e).is_ok() {
                loop {
                    if e.th32ProcessID == pid {
                        let n = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
                        found = Some(String::from_utf16_lossy(&e.szExeFile[..n]));
                        break;
                    }
                    if Process32NextW(snap, &mut e).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);
            found
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sees_a_busy_port() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        assert!(port_busy(port));
        drop(l);
        assert!(!port_busy(port));
    }

    #[cfg(windows)]
    #[test]
    fn finds_who_listens_on_a_port() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let (pid, _) = port_owner(port).expect("this test's own listener");
        assert_eq!(pid, std::process::id());
    }

    #[cfg(windows)]
    #[test]
    fn a_child_joins_the_job() {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Threading::OpenProcess;
        let mut c = std::process::Command::new("cmd").args(["/c", "ping -n 3 127.0.0.1 >nul"]).spawn().unwrap();
        adopt(c.id());
        let inside = unsafe {
            use windows::Win32::System::JobObjects::IsProcessInJob;
            use windows::Win32::System::Threading::PROCESS_QUERY_LIMITED_INFORMATION;
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, c.id()).unwrap();
            let mut r = windows::core::BOOL(0);
            IsProcessInJob(h, Some(win::job().unwrap().0), &mut r).unwrap();
            let _ = CloseHandle(h);
            r.as_bool()
        };
        assert!(inside, "the child is in the app's job, so it ends with the app");
        let _ = c.kill();
        let _ = c.wait();
    }
}
