//! Run a setup helper without inheriting package selection, a project or a terminal.
use super::{Result, error};
use std::{
    env,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

pub(super) fn command(program: &Path, work: &Path) -> Command {
    let mut command = Command::new(program);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
        // SAFETY: umask is async-signal-safe and only affects the forked child.
        unsafe {
            command.pre_exec(|| {
                libc::umask(0o077);
                Ok(())
            });
        }
    }
    command
        .current_dir(work)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, _) in env::vars_os() {
        let name = key.to_string_lossy().to_ascii_uppercase();
        if ["UV_", "PIP_", "PYTHON", "CONDA_"]
            .iter()
            .any(|p| name.starts_with(p))
            || matches!(
                name.as_str(),
                "WAF"
                    | "VIRTUAL_ENV"
                    | "__PYVENV_LAUNCHER__"
                    | "LD_PRELOAD"
                    | "LD_LIBRARY_PATH"
                    | "DYLD_LIBRARY_PATH"
                    | "DYLD_INSERT_LIBRARIES"
            )
        {
            command.env_remove(key);
        }
    }
    command
        .env(
            "PIP_CONFIG_FILE",
            if cfg!(windows) { "nul" } else { "/dev/null" },
        )
        .env("PIP_DISABLE_PIP_VERSION_CHECK", "1")
        .env("UV_NO_CONFIG", "1")
        .env("UV_NO_PYTHON_DOWNLOADS", "1")
        .env("UV_LINK_MODE", "copy")
        .env("UV_NO_PROGRESS", "1");
    command
}

pub(super) fn programs(name: &str) -> Vec<PathBuf> {
    let filename = format!("{}{}", name, env::consts::EXE_SUFFIX);
    env::split_paths(&env::var_os("PATH").unwrap_or_default())
        .filter(|dir| dir.is_absolute())
        .map(|p| p.join(&filename))
        .filter(|p| p.is_file())
        .collect()
}

// Drain both streams, retaining only a bounded diagnostic tail.
fn drain(mut stream: impl Read + Send + 'static) -> thread::JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut output = Vec::new();
        let mut block = [0; 4096];
        while let Ok(n) = stream.read(&mut block) {
            if n == 0 {
                break;
            }
            output.extend_from_slice(&block[..n]);
            if output.len() > 8192 {
                output.drain(..output.len() - 8192);
            }
        }
        output
    })
}

#[cfg(windows)]
fn job(child: &std::process::Child) -> std::io::Result<std::os::windows::io::OwnedHandle> {
    use std::{
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
        ptr,
    };
    use windows_sys::Win32::System::JobObjects::*;
    // SAFETY: The owned handle closes the unnamed, non-inherited job on every exit.
    let raw = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
    if raw.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    let job = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    if unsafe {
        SetInformationJobObject(
            raw,
            JobObjectExtendedLimitInformation,
            ptr::from_ref(&limits).cast(),
            size_of_val(&limits) as u32,
        )
    } == 0
        || unsafe { AssignProcessToJobObject(raw, child.as_raw_handle()) } == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    Ok(job)
}

#[cfg(unix)]
mod cancellation {
    use std::sync::atomic::{AtomicBool, Ordering};
    static CANCELLED: AtomicBool = AtomicBool::new(false);
    extern "C" fn cancel(_: libc::c_int) {
        CANCELLED.store(true, Ordering::Relaxed);
    }

    // Setup is a foreground CLI. Its helpers run in their own process
    // group so cancellation also reaches a compiler's subprocesses.
    pub(super) struct Watch(libc::sighandler_t, libc::sighandler_t);
    impl Watch {
        pub(super) fn start() -> Self {
            CANCELLED.store(false, Ordering::Relaxed);
            let handler = cancel as *const () as libc::sighandler_t;
            // SAFETY: cancel has the signal ABI and only sets an atomic flag.
            unsafe {
                Self(
                    libc::signal(libc::SIGINT, handler),
                    libc::signal(libc::SIGTERM, handler),
                )
            }
        }
        pub(super) fn cancelled(&self) -> bool {
            CANCELLED.load(Ordering::Relaxed)
        }
    }
    impl Drop for Watch {
        fn drop(&mut self) {
            // SAFETY: Restore the exact handlers observed on entry.
            unsafe {
                libc::signal(libc::SIGINT, self.0);
                libc::signal(libc::SIGTERM, self.1);
            }
        }
    }
}

pub(super) fn run(cmd: &mut Command, seconds: u64) -> Result<String> {
    #[cfg(unix)]
    let watch = cancellation::Watch::start();
    let mut child = cmd.spawn().map_err(|e| {
        error(
            "helper_failed",
            format!(
                "Could not start {}: {e}",
                cmd.get_program().to_string_lossy()
            ),
        )
    })?;
    #[cfg(windows)]
    let _job = job(&child).inspect_err(|_| {
        let _ = child.kill();
        let _ = child.wait();
    })?;
    let out = drain(child.stdout.take().unwrap());
    let err = drain(child.stderr.take().unwrap());
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()?
            && out.is_finished()
            && err.is_finished()
        {
            break status;
        }
        #[cfg(unix)]
        let cancelled = watch.cancelled();
        #[cfg(windows)]
        let cancelled = false;
        if cancelled || start.elapsed() > Duration::from_secs(seconds) {
            #[cfg(unix)]
            // SAFETY: the child is the leader of its own process group.
            unsafe {
                libc::kill(-(child.id() as i32), libc::SIGKILL);
            }
            let _ = child.kill();
            let _ = child.wait();
            if cancelled {
                return Err(error("cancelled", "Setup was cancelled."));
            }
            return Err(error("helper_timeout", "Setup helper timed out."));
        }
        thread::sleep(Duration::from_millis(40));
    };
    let out = out.join().unwrap_or_default();
    let err = err.join().unwrap_or_default();
    if !status.success() {
        let message = String::from_utf8_lossy(if err.is_empty() { &out } else { &err });
        let detail = message
            .lines()
            .rev()
            .find(|line| !line.trim().is_empty() && !line.contains("://"))
            .unwrap_or("Check the required system libraries and package network access.");
        return Err(error(
            "helper_failed",
            format!(
                "{} exited with {status}. {}",
                cmd.get_program().to_string_lossy(),
                detail.chars().take(600).collect::<String>()
            ),
        ));
    }
    Ok(String::from_utf8_lossy(&out).trim().to_owned())
}
