use nix::sys::signal::{self, Signal};
use nix::unistd::Pid;
use stacer_plus_shared::ProcessItem;
use std::ffi::{OsStr, OsString};
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::Instant;
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, ThreadKind, UpdateKind};

pub struct ProcessManager;

fn refresh_kind() -> ProcessRefreshKind {
    ProcessRefreshKind::nothing()
        .with_cpu()
        .with_memory()
        .with_user(UpdateKind::Always)
        .with_cmd(UpdateKind::Always)
}

fn command_line(args: &[OsString]) -> String {
    args.join(OsStr::new(" ")).to_string_lossy().into_owned()
}

fn shared_system() -> &'static Mutex<(System, Instant)> {
    static SYSTEM: OnceLock<Mutex<(System, Instant)>> = OnceLock::new();
    SYSTEM.get_or_init(|| {
        let mut sys = System::new();
        sys.refresh_processes_specifics(ProcessesToUpdate::All, true, refresh_kind());
        Mutex::new((sys, Instant::now()))
    })
}

impl ProcessManager {
    pub fn list_processes() -> Vec<ProcessItem> {
        let mut guard = match shared_system().lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let (system, previous) = &mut *guard;
        // Refreshing tasks faster than the global CPU counter loses the process delta.
        if let Some(wait) = sysinfo::MINIMUM_CPU_UPDATE_INTERVAL.checked_sub(previous.elapsed()) {
            thread::sleep(wait);
        }
        system.refresh_processes_specifics(ProcessesToUpdate::All, true, refresh_kind());
        *previous = Instant::now();

        let mut list: Vec<ProcessItem> = system
            .processes()
            .iter()
            .filter(|(_, proc)| proc.thread_kind() != Some(ThreadKind::Userland))
            .map(|(pid, proc)| {
                let user_str = proc
                    .user_id()
                    .map(|u| u.to_string())
                    .unwrap_or_else(|| "unknown".to_string());

                ProcessItem {
                    pid: pid.as_u32(),
                    name: proc.name().to_string_lossy().to_string(),
                    cpu_usage: proc.cpu_usage(),
                    memory_bytes: proc.memory(),
                    virtual_memory_bytes: proc.virtual_memory(),
                    user: user_str,
                    status: format!("{:?}", proc.status()),
                    run_time_secs: proc.run_time(),
                    cmd: command_line(proc.cmd()),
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
                let kill_bin = crate::util::find_program("kill")
                    .ok_or_else(|| "The kill command is unavailable on this system.".to_string())?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_list_contains_the_leader_but_not_its_worker_thread() {
        let pid = std::process::id();
        let thread = std::fs::read_link("/proc/thread-self").unwrap();
        let tid: u32 = thread
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .parse()
            .unwrap();
        assert_ne!(pid, tid);
        let start = std::time::Instant::now();
        let rows = ProcessManager::list_processes();
        assert!(start.elapsed() >= sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
        assert!(rows.iter().any(|row| row.pid == pid));
        assert!(!rows.iter().any(|row| row.pid == tid));
    }

    #[test]
    fn refresh_reads_the_test_process_command_line() {
        let pid = sysinfo::Pid::from_u32(std::process::id());
        let mut system = System::new();
        system.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, refresh_kind());
        let args = system.process(pid).unwrap().cmd();
        assert_eq!(args.first(), std::env::args_os().next().as_ref());
    }

    #[test]
    fn command_arguments_are_searchable_and_missing_data_stays_empty() {
        assert_eq!(
            command_line(&["/bin/demo".into(), "--quiet".into()]),
            "/bin/demo --quiet"
        );
        assert_eq!(command_line(&[]), "");
    }
}
