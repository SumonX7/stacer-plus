use stacer_plus_shared::{CpuCoreInfo, DiskInfo, NetworkStats, SystemMetrics};
use std::sync::Mutex;
use std::time::Instant;
use sysinfo::{CpuRefreshKind, Disks, Networks, System};

pub struct SystemTracker {
    pub sys: System,
    pub disks: Disks,
    pub networks: Networks,
    pub last_rx_total: u64,
    pub last_tx_total: u64,
    pub last_net_time: Instant,
}

fn is_ignored_interface(name: &str) -> bool {
    name == "lo"
        || name.starts_with("lo:")
        || name.starts_with("veth")
        || name.starts_with("docker")
        || name.starts_with("br-")
        || name.starts_with("virbr")
        || name.starts_with("vnet")
}

fn is_real_filesystem(file_system: &str, total_space: u64) -> bool {
    total_space > 0
        && !matches!(
            file_system,
            "squashfs"
                | "tmpfs"
                | "devtmpfs"
                | "proc"
                | "sysfs"
                | "cgroup"
                | "cgroup2"
                | "overlay"
                | "efivarfs"
                | "securityfs"
                | "selinuxfs"
                | "debugfs"
                | "tracefs"
                | "pstore"
                | "autofs"
                | "mqueue"
                | "hugetlbfs"
                | "rpc_pipefs"
                | "fuse.gvfsd-fuse"
                | "fuse.portal"
                | "nsfs"
                | "binfmt_misc"
        )
}

fn dedupe_disks(mut disks: Vec<DiskInfo>) -> Vec<DiskInfo> {
    disks.sort_by(|a, b| {
        let root_a = a.mount_point != "/";
        let root_b = b.mount_point != "/";
        root_a
            .cmp(&root_b)
            .then_with(|| a.mount_point.len().cmp(&b.mount_point.len()))
            .then_with(|| a.mount_point.cmp(&b.mount_point))
    });
    let mut seen_mounts = std::collections::HashSet::new();
    let mut seen_devices = std::collections::HashSet::new();
    disks.retain(|disk| {
        if !seen_mounts.insert(disk.mount_point.clone()) {
            return false;
        }
        // Btrfs subvolumes and bind mounts report the same underlying device,
        // filesystem and total size at multiple mount points. Keep the primary
        // mount (root first, otherwise the shortest path) per physical volume.
        if disk.name.starts_with("/dev/") {
            let key = (disk.name.clone(), disk.file_system.clone(), disk.total_space);
            if !seen_devices.insert(key) {
                return false;
            }
        }
        true
    });
    disks
}

impl SystemTracker {
    pub fn new() -> Self {
        let mut sys = System::new_all();
        sys.refresh_all();
        // sysinfo needs two samples separated by its minimum interval before CPU
        // percentages are meaningful; otherwise the first dashboard paint shows 0%.
        std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
        sys.refresh_cpu_usage();
        let disks = Disks::new_with_refreshed_list();
        let networks = Networks::new_with_refreshed_list();

        let mut total_rx = 0;
        let mut total_tx = 0;
        for (name, net) in networks.iter() {
            if is_ignored_interface(name) {
                continue;
            }
            total_rx += net.total_received();
            total_tx += net.total_transmitted();
        }

        Self {
            sys,
            disks,
            networks,
            last_rx_total: total_rx,
            last_tx_total: total_tx,
            last_net_time: Instant::now(),
        }
    }

    pub fn collect_metrics(&mut self) -> SystemMetrics {
        self.sys
            .refresh_cpu_specifics(CpuRefreshKind::nothing().with_cpu_usage().with_frequency());
        self.sys.refresh_memory();
        self.disks.refresh(true);
        self.networks.refresh(true);

        let os_name = System::name().unwrap_or_else(|| "Linux".to_string());
        let kernel_version = System::kernel_version().unwrap_or_else(|| "Unknown".to_string());
        let os_version = System::os_version().unwrap_or_else(|| "".to_string());
        let hostname = System::host_name().unwrap_or_else(|| "localhost".to_string());
        let uptime_secs = System::uptime();

        let cpus = self.sys.cpus();
        let cpu_overall_usage = self.sys.global_cpu_usage();
        let cpu_threads = cpus.len();
        let cpu_physical_cores = self.sys.physical_core_count().unwrap_or(cpu_threads);

        let cpu_model = if let Some(cpu) = cpus.first() {
            cpu.brand().to_string()
        } else {
            "Unknown CPU".to_string()
        };

        let cpu_cores: Vec<CpuCoreInfo> = cpus
            .iter()
            .enumerate()
            .map(|(i, cpu)| CpuCoreInfo {
                name: format!("Core {}", i),
                usage: cpu.cpu_usage(),
                frequency: cpu.frequency(),
            })
            .collect();

        let total_memory = self.sys.total_memory();
        let used_memory = self.sys.used_memory();
        let free_memory = self.sys.free_memory();
        let available_memory = self.sys.available_memory();

        let total_swap = self.sys.total_swap();
        let used_swap = self.sys.used_swap();
        let free_swap = self.sys.free_swap();

        let disks: Vec<DiskInfo> = self
            .disks
            .iter()
            .filter_map(|disk| {
                let file_system = disk.file_system().to_string_lossy().to_string();
                let total_space = disk.total_space();
                if !is_real_filesystem(&file_system, total_space) {
                    return None;
                }
                let name = disk.name().to_string_lossy().to_string();
                Some(DiskInfo {
                    name: if name.trim().is_empty() {
                        file_system.clone()
                    } else {
                        name
                    },
                    mount_point: disk.mount_point().to_string_lossy().to_string(),
                    total_space,
                    available_space: disk.available_space(),
                    file_system,
                    is_removable: disk.is_removable(),
                })
            })
            .collect();
        let disks = dedupe_disks(disks);

        let now = Instant::now();
        let elapsed_secs = now.duration_since(self.last_net_time).as_secs_f64();

        let mut total_rx = 0;
        let mut total_tx = 0;
        let mut networks: Vec<NetworkStats> = self
            .networks
            .iter()
            .filter(|(name, _)| !is_ignored_interface(name))
            .map(|(name, net)| {
                total_rx += net.total_received();
                total_tx += net.total_transmitted();
                NetworkStats {
                    interface_name: name.clone(),
                    rx_bytes: net.total_received(),
                    tx_bytes: net.total_transmitted(),
                    rx_packets: net.total_packets_received(),
                    tx_packets: net.total_packets_transmitted(),
                }
            })
            .collect();
        networks.sort_by(|a, b| {
            let active_a = a.rx_packets == 0 && a.tx_packets == 0;
            let active_b = b.rx_packets == 0 && b.tx_packets == 0;
            active_a
                .cmp(&active_b)
                .then_with(|| a.interface_name.cmp(&b.interface_name))
        });

        let (download_speed, upload_speed) = if elapsed_secs > 0.05 {
            (
                (total_rx.saturating_sub(self.last_rx_total) as f64 / elapsed_secs) as u64,
                (total_tx.saturating_sub(self.last_tx_total) as f64 / elapsed_secs) as u64,
            )
        } else {
            (0, 0)
        };

        self.last_rx_total = total_rx;
        self.last_tx_total = total_tx;
        self.last_net_time = now;

        SystemMetrics {
            os_name,
            kernel_version,
            os_version,
            hostname,
            uptime_secs,
            cpu_model: cpu_model.clone(),
            cpu_brand: cpu_model,
            cpu_count: cpu_threads,
            cpu_physical_cores,
            cpu_threads,
            cpu_overall_usage,
            cpu_cores,
            total_memory,
            used_memory,
            free_memory,
            available_memory,
            total_swap,
            used_swap,
            free_swap,
            current_download_speed: download_speed,
            current_upload_speed: upload_speed,
            total_received_bytes: total_rx,
            total_transmitted_bytes: total_tx,
            disks,
            networks,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_and_container_interfaces_are_not_counted() {
        assert!(is_ignored_interface("lo"));
        assert!(is_ignored_interface("veth1234"));
        assert!(is_ignored_interface("docker0"));
        assert!(is_ignored_interface("br-abcdef"));
        assert!(!is_ignored_interface("wlan0"));
        assert!(!is_ignored_interface("enp3s0"));
        assert!(!is_ignored_interface("tun0"));
    }

    #[test]
    fn virtual_and_empty_filesystems_are_filtered_out() {
        assert!(!is_real_filesystem("tmpfs", 8 * 1024 * 1024));
        assert!(!is_real_filesystem("squashfs", 128 * 1024 * 1024));
        assert!(!is_real_filesystem("btrfs", 0));
        assert!(is_real_filesystem("btrfs", 100 * 1024 * 1024));
        assert!(is_real_filesystem("ext4", 100 * 1024 * 1024));
        assert!(!is_real_filesystem("selinuxfs", 100 * 1024 * 1024));
    }

    #[test]
    fn btrfs_subvolumes_are_deduplicated_to_primary_mount() {
        let mk = |name: &str, mount_point: &str, fs: &str, total: u64| DiskInfo {
            name: name.to_string(),
            mount_point: mount_point.to_string(),
            total_space: total,
            available_space: total / 2,
            file_system: fs.to_string(),
            is_removable: false,
        };
        let input = vec![
            mk("/dev/nvme0n1p2", "/var", "btrfs", 70),
            mk("/dev/nvme0n1p2", "/.snapshots", "btrfs", 70),
            mk("/dev/nvme0n1p2", "/", "btrfs", 70),
            mk("/dev/nvme0n1p2", "/opt", "btrfs", 70),
            mk("/dev/nvme0n1p1", "/boot/efi", "vfat", 5),
            mk("/dev/nvme0n1p4", "/home", "xfs", 150),
            mk("/dev/mmcblk0p1", "/run/media/spark/SM", "ext4", 58),
            mk("/dev/nvme0n1p2", "/var-quota", "btrfs", 40),
        ];
        let deduped = dedupe_disks(input);
        let mounts: Vec<&str> = deduped.iter().map(|d| d.mount_point.as_str()).collect();
        assert_eq!(
            mounts,
            vec!["/", "/home", "/boot/efi", "/var-quota", "/run/media/spark/SM"]
        );
    }
}

pub type SystemState = Mutex<SystemTracker>;

fn get_available_memory_bytes() -> u64 {
    if let Ok(content) = std::fs::read_to_string("/proc/meminfo") {
        for line in content.lines() {
            if line.starts_with("MemAvailable:") {
                let parts: Vec<&str> = line.split_whitespace().collect();
                if parts.len() >= 2 {
                    if let Ok(kb) = parts[1].parse::<u64>() {
                        return kb * 1024;
                    }
                }
            }
        }
    }
    0
}

fn format_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 * 1024 {
        format!("{:.2} GiB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
    } else if bytes >= 1024 * 1024 {
        format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{} B", bytes)
    }
}

pub fn clean_ram_caches() -> Result<String, String> {
    let avail_before = get_available_memory_bytes();
    let mut executed = false;

    // 1. Try directly if process or user has write access to /proc/sys/vm/drop_caches
    if let Ok(mut file) = std::fs::OpenOptions::new().write(true).open("/proc/sys/vm/drop_caches") {
        use std::io::Write;
        let _ = std::process::Command::new("sync").output();
        if file.write_all(b"3\n").is_ok() {
            executed = true;
        }
    }

    // 2. Try running dedicated helper directly (SUID binary: fast & passwordless)
    let helper_path = "/usr/bin/stacer-plus-clean-ram";
    if !executed && std::path::Path::new(helper_path).exists() {
        if let Ok(status) = std::process::Command::new(helper_path).status() {
            if status.success() {
                executed = true;
            }
        }
    }

    // 3. Try pkexec with helper (authorized passwordless by polkit rule)
    if !executed && std::path::Path::new(helper_path).exists() {
        if let Ok(status) = std::process::Command::new("pkexec")
            .arg(helper_path)
            .status()
        {
            if status.success() {
                executed = true;
            }
        }
    }

    // 4. Try sudo -n non-interactive
    if !executed && std::path::Path::new(helper_path).exists() {
        if let Ok(status) = std::process::Command::new("sudo")
            .args(["-n", helper_path])
            .status()
        {
            if status.success() {
                executed = true;
            }
        }
    }

    // 5. Fallback: pkexec with tee (no shell string) if helper is not yet installed
    if !executed {
        let Some(pkexec) = crate::util::find_program("pkexec") else {
            return Err("pkexec is unavailable to request administrator permission.".to_string());
        };
        let Some(tee) = crate::util::find_program("tee") else {
            return Err("tee is unavailable to write /proc/sys/vm/drop_caches.".to_string());
        };
        unsafe { libc::sync() };
        let mut child = std::process::Command::new(pkexec)
            .arg(tee)
            .arg("/proc/sys/vm/drop_caches")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| format!("Failed to execute drop_caches: {}", e))?;
        if let Some(mut stdin) = child.stdin.take() {
            use std::io::Write;
            let _ = stdin.write_all(b"3\n");
        }
        let out = child
            .wait_with_output()
            .map_err(|e| format!("Failed to execute drop_caches: {}", e))?;
        if out.status.success() {
            executed = true;
        } else {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(if err.trim().is_empty() {
                "RAM clean was cancelled or permission denied".to_string()
            } else {
                err.trim().to_string()
            });
        }
    }

    let _ = executed;
    std::thread::sleep(std::time::Duration::from_millis(150));
    let avail_after = get_available_memory_bytes();
    let freed = avail_after.saturating_sub(avail_before);

    if freed > 1024 * 1024 {
        Ok(format!("Successfully freed {} of RAM cache!", format_bytes(freed)))
    } else {
        Ok("RAM cache cleared! (System cache was already clean)".to_string())
    }
}
