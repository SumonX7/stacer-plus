use nix::sys::signal::{self, Signal};
use nix::unistd::Pid;
use stacer_plus_shared::ProcessItem;
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::Duration;
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

pub struct ProcessManager;

fn shared_system() -> &'static Mutex<System> {
    static SYSTEM: OnceLock<Mutex<System>> = OnceLock::new();
    SYSTEM.get_or_init(|| {
        let mut sys = System::new();
        sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing()
                .with_cpu()
                .with_memory()
                .with_user(UpdateKind::Always),
        );
        thread::sleep(Duration::from_millis(120));
        sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing()
                .with_cpu()
                .with_memory()
                .with_user(UpdateKind::Always),
        );
        Mutex::new(sys)
    })
}

impl ProcessManager {
    pub fn list_processes() -> Vec<ProcessItem> {
        let mut guard = match shared_system().lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing()
                .with_cpu()
                .with_memory()
                .with_user(UpdateKind::Always),
        );

        let mut list: Vec<ProcessItem> = guard
            .processes()
            .iter()
            .map(|(pid, proc)| {
                let user_str = proc
                    .user_id()
                    .map(|u| u.to_string())
                    .unwrap_or_else(|| "unknown".to_string());

                let cmd_str = proc
                    .cmd()
                    .iter()
                    .map(|s| s.to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join(" ");

                ProcessItem {
                    pid: pid.as_u32(),
                    name: proc.name().to_string_lossy().to_string(),
                    cpu_usage: proc.cpu_usage(),
                    memory_bytes: proc.memory(),
                    virtual_memory_bytes: proc.virtual_memory(),
                    user: user_str,
                    status: format!("{:?}", proc.status()),
                    run_time_secs: proc.run_time(),
                    cmd: if cmd_str.is_empty() {
                        proc.name().to_string_lossy().to_string()
                    } else {
                        cmd_str
                    },
                }
            })
            .collect();

        list.sort_by(|a, b| {
            b.cpu_usage
                .partial_cmp(&a.cpu_usage)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.memory_bytes.cmp(&a.memory_bytes))
        });

        list
    }

    pub fn terminate_process(pid: u32, force: bool) -> Result<(), String> {
        if pid <= 1 || pid > i32::MAX as u32 {
            return Err("Invalid process ID.".to_string());
        }
        let raw_pid = pid as i32;
        let sig = if force {
            Signal::SIGKILL
        } else {
            Signal::SIGTERM
        };

        match signal::kill(Pid::from_raw(raw_pid), sig) {
            Ok(()) => Ok(()),
            Err(nix::errno::Errno::EPERM) => {
                let pkexec = crate::util::find_program("pkexec").ok_or_else(|| {
                    "This process belongs to another user and pkexec is unavailable.".to_string()
                })?;
                let kill_bin = crate::util::find_program("kill").ok_or_else(|| {
                    "The kill command is unavailable on this system.".to_string()
                })?;
                let signal_arg = if force { "-KILL" } else { "-TERM" };
                let status = Command::new(pkexec)
                    .arg(kill_bin)
                    .args([signal_arg, "--", &pid.to_string()])
                    .status()
                    .map_err(|e| format!("Failed to request administrator permission: {e}"))?;
                if status.success() {
                    Ok(())
                } else {
                    Err(format!(
                        "Administrator permission was cancelled or denied for PID {pid}."
                    ))
                }
            }
            Err(e) => Err(format!("Failed to send signal to PID {}: {}", pid, e)),
        }
    }
}
