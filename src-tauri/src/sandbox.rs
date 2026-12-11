//! Limits on what a command the model runs with `run_shell` can use.
//!
//! One interface for every platform; each platform fills in what its operating system can enforce, and
//! [`capabilities`] says which that is, so nothing claims more than it does.
//!
//! * **Windows (here):** the command and everything it starts go into a Job Object with a limit on how many
//!   processes are alive at once and on the memory they commit together. A fork bomb or a runaway allocation hits the
//!   limit instead of the whole computer. The Job Object does **not** stop a command writing outside the workspace:
//!   that needs a restricted token or an AppContainer, which is not built yet.
//! * **Linux (planned, docs/LINUX_PORT.md):** `bwrap` or Landlock for the workspace boundary, plus cgroup or rlimit
//!   limits. Until then these functions do nothing there.
//!
//! The command has already started when [`confine`] runs (the process id is only known after the spawn), so a program
//! it starts in the first few milliseconds can escape the limits. A shell takes far longer than that to start running
//! the command it was given, so this is a gap in principle more than in practice.
use crate::store::Settings;

/// Most commands need only a handful of processes, but a build tool can start many. Below this the shell cannot run
/// anything, so a smaller setting is raised to it.
const MIN_PROCESSES: u32 = 8;
/// The shell itself commits about 100 MiB; a limit below this would stop every command from starting.
const MIN_MEMORY_MIB: u64 = 256;

/// What a command may use. `0` means no limit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Policy {
    /// processes alive at once, the shell included
    pub max_processes: u32,
    /// memory the processes may commit together, in MiB
    pub max_memory_mib: u64,
}

impl Policy {
    pub fn from_settings(s: &Settings) -> Self {
        Policy {
            max_processes: if s.shell_max_processes == 0 { 0 } else { s.shell_max_processes.max(MIN_PROCESSES) },
            max_memory_mib: if s.shell_max_memory_mib == 0 { 0 } else { s.shell_max_memory_mib.max(MIN_MEMORY_MIB) },
        }
    }

    /// Nothing to enforce.
    pub fn is_none(&self) -> bool {
        self.max_processes == 0 && self.max_memory_mib == 0
    }
}

/// What this platform can enforce.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Capabilities {
    pub process_limit: bool,
    pub memory_limit: bool,
    /// writes limited to the workspace by the operating system (not by Harness's own checks)
    pub confines_writes: bool,
}

pub fn capabilities() -> Capabilities {
    Capabilities { process_limit: cfg!(windows), memory_limit: cfg!(windows), confines_writes: false }
}

/// For the settings page: which of the limits are really enforced here.
#[tauri::command]
pub fn sandbox_capabilities() -> Capabilities {
    capabilities()
}

/// Apply `policy` to a command that has just been started. An error means the limits are NOT in force: the caller
/// ends the command rather than run it unlimited.
#[cfg(windows)]
pub fn confine(pid: u32, policy: &Policy) -> Result<(), String> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_JOB_MEMORY,
    };
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE};
    if policy.is_none() || pid == 0 {
        return Ok(());
    }
    unsafe {
        let job = CreateJobObjectW(None, None).map_err(|e| format!("could not create the limit group: {e}"))?;
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        if policy.max_processes > 0 {
            info.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
            info.BasicLimitInformation.ActiveProcessLimit = policy.max_processes;
        }
        if policy.max_memory_mib > 0 {
            info.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_JOB_MEMORY;
            info.JobMemoryLimit = usize::try_from(policy.max_memory_mib.saturating_mul(1024 * 1024)).unwrap_or(usize::MAX);
        }
        let size = std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
        let result = SetInformationJobObject(job, JobObjectExtendedLimitInformation, &info as *const _ as *const _, size)
            .map_err(|e| format!("could not set the limits: {e}"))
            .and_then(|_| {
                let p = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, false, pid).map_err(|e| format!("could not reach the command's process: {e}"))?;
                let r = AssignProcessToJobObject(job, p).map_err(|e| format!("could not apply the limits: {e}"));
                let _ = CloseHandle(p);
                r
            });
        // The group lives on while the command's processes do, with its limits, even though the handle is closed here.
        // It has no kill-on-close flag: a command that leaves something running behaves as it always did.
        let _ = CloseHandle(job);
        result
    }
}

#[cfg(not(windows))]
pub fn confine(_pid: u32, _policy: &Policy) -> Result<(), String> {
    Ok(())
}

/// Apply the limits to a started command, or end it and say why. Used by every place that runs a shell command.
pub fn confine_or_kill(pid: u32, policy: &Policy) -> Result<(), String> {
    confine(pid, policy)
        .inspect_err(|_| crate::platform::kill_tree(pid))
        .map_err(|e| format!("the command was not run: {e}. Turn the shell limits off in Settings → Agent (set both to 0) to run without them."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Stdio;

    #[test]
    fn settings_become_a_policy_with_floors() {
        let mut s = Settings { shell_max_processes: 0, shell_max_memory_mib: 0, ..Default::default() };
        assert!(Policy::from_settings(&s).is_none());
        s.shell_max_processes = 2;
        s.shell_max_memory_mib = 10;
        let p = Policy::from_settings(&s);
        assert_eq!((p.max_processes, p.max_memory_mib), (MIN_PROCESSES, MIN_MEMORY_MIB), "a limit too small to run a shell is raised");
        s.shell_max_processes = 500;
        s.shell_max_memory_mib = 4096;
        let p = Policy::from_settings(&s);
        assert_eq!((p.max_processes, p.max_memory_mib), (500, 4096));
    }

    #[test]
    fn the_default_policy_changes_nothing() {
        assert!(Policy::default().is_none());
        assert!(confine(std::process::id(), &Policy::default()).is_ok());
    }

    #[test]
    fn capabilities_never_claim_write_confinement_yet() {
        assert!(!capabilities().confines_writes);
    }

    /// Run a shell command with `policy`; returns its stdout.
    #[cfg(windows)]
    async fn run(script: &str, policy: &Policy) -> String {
        let mut c = crate::platform::shell_command(script);
        crate::platform::background(&mut c).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
        let child = c.spawn().unwrap();
        let pid = child.id().unwrap();
        // the app's own group first, as a background task does: the limit group must nest inside it
        crate::procjob::adopt(pid);
        confine_or_kill(pid, policy).expect("limits applied");
        let out = tokio::time::timeout(std::time::Duration::from_secs(60), child.wait_with_output()).await.expect("the command ended").unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    #[cfg(windows)]
    const HOG: &str = "try { $a = New-Object byte[] 1500MB; 'allocated' } catch { 'refused' }";

    #[cfg(windows)]
    #[tokio::test]
    async fn the_memory_limit_stops_a_runaway_allocation() {
        // the control: with no limit the same command gets its memory, so the test is not passing for another reason
        assert!(run(HOG, &Policy::default()).await.contains("allocated"));
        let limited = Policy { max_processes: 0, max_memory_mib: 700 };
        assert!(run("'fine'", &limited).await.contains("fine"), "an ordinary command still runs inside the limit");
        let out = run(HOG, &limited).await;
        assert!(!out.contains("allocated"), "the limit held: {out}");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn the_process_limit_stops_a_fork_storm() {
        // counts only the processes this command started itself: others (parallel tests) do not matter
        let storm = "$ps = @(); \
                     1..40 | ForEach-Object { try { $ps += Start-Process cmd -ArgumentList '/c','ping -n 6 127.0.0.1 >nul' -WindowStyle Hidden -PassThru -ErrorAction Stop } catch {} }; \
                     Start-Sleep -Milliseconds 500; \
                     Write-Output ('alive=' + @($ps | Where-Object { -not $_.HasExited }).Count)";
        let out = run(storm, &Policy { max_processes: 12, max_memory_mib: 0 }).await;
        let alive: u32 = out.trim().rsplit('=').next().and_then(|n| n.trim().parse().ok()).unwrap_or(999);
        assert!(alive <= 12, "at most the limit stayed alive: {out}");
        let free = run(storm, &Policy::default()).await;
        let free_alive: u32 = free.trim().rsplit('=').next().and_then(|n| n.trim().parse().ok()).unwrap_or(0);
        assert!(free_alive > 12, "without a limit they all run, so the test measures the limit: {free}");
    }
}
