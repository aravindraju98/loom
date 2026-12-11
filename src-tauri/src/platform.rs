//! What differs between Windows and Linux when the app starts and ends other programs. The rest of the app calls
//! these instead of naming `powershell`, `taskkill` or Windows creation flags itself.
//!
//! Every child the app starts goes through [`background`]: on Windows it gets no console window; on Linux it gets a
//! process group of its own, so [`kill_tree`] can end it together with everything it started (what `taskkill /T`
//! does on Windows).
use tokio::process::Command;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Set up a child the app starts (see the module docs). Returns the command for chaining.
pub fn background(c: &mut Command) -> &mut Command {
    #[cfg(windows)]
    c.creation_flags(CREATE_NO_WINDOW);
    #[cfg(unix)]
    c.process_group(0);
    c
}

/// What the model is told about the shell `run_shell` uses, so it writes commands for it.
pub const SHELL_LABEL: &str = if cfg!(windows) {
    "PowerShell on Windows"
} else if cfg!(target_os = "macos") {
    "bash on macOS"
} else {
    "bash on Linux"
};

/// A command that runs `script` in the platform's shell: PowerShell on Windows, bash on Linux (sh if bash is
/// missing). Not yet set up with [`background`].
pub fn shell_command(script: &str) -> Command {
    #[cfg(windows)]
    {
        let mut c = Command::new("powershell");
        c.args(["-NoProfile", "-NonInteractive", "-Command", script]);
        c
    }
    #[cfg(not(windows))]
    {
        let sh = if std::path::Path::new("/bin/bash").is_file() || std::path::Path::new("/usr/bin/bash").is_file() { "bash" } else { "sh" };
        let mut c = Command::new(sh);
        c.args(["-c", script]);
        c
    }
}

/// End a process and everything it started, at once (no chance to clean up). Does nothing for pid 0.
pub fn kill_tree(pid: u32) {
    if pid == 0 {
        return;
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    #[cfg(unix)]
    {
        let Ok(pid) = i32::try_from(pid) else { return };
        // SAFETY: kill(2) only takes integers. A negative pid addresses the process group that [`background`] made;
        // if there is none (the child was started some other way), end the process itself.
        unsafe {
            if libc::kill(-pid, libc::SIGKILL) != 0 {
                libc::kill(pid, libc::SIGKILL);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Stdio;

    #[tokio::test]
    async fn shell_runs_a_command() {
        let mut c = shell_command("echo hello");
        background(&mut c).stdout(Stdio::piped());
        let o = c.output().await.unwrap();
        assert!(o.status.success());
        assert_eq!(String::from_utf8_lossy(&o.stdout).trim(), "hello");
    }

    #[tokio::test]
    async fn kill_tree_ends_a_child() {
        #[cfg(windows)]
        let script = "Start-Sleep -Seconds 30";
        #[cfg(not(windows))]
        let script = "sleep 30";
        let mut c = shell_command(script);
        background(&mut c);
        let mut child = c.spawn().unwrap();
        kill_tree(child.id().unwrap());
        let st = tokio::time::timeout(std::time::Duration::from_secs(10), child.wait()).await.expect("the child ended").unwrap();
        assert!(!st.success());
    }
}
