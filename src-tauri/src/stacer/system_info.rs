use stacer_plus_shared::{CpuCoreInfo, DiskInfo, IpcError, NetworkStats, SystemMetrics};
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::Mutex;
use std::time::Instant;
use sysinfo::{CpuRefreshKind, DiskRefreshKind, Disks, Networks, System};

pub struct SystemTracker {
    pub sys: System,
    pub disks: Disks,
    pub networks: Networks,
    network_sampler: NetworkSampler,
}

#[derive(Clone, Copy)]
struct NetBaseline {
    index: u32,
    at: Instant,
    rx: u64,
    tx: u64,
}

#[derive(Default)]
struct NetworkSampler {
    previous: std::collections::HashMap<String, NetBaseline>,
}

struct Link {
    index: u32,
    at: Instant,
    physical: bool,
    row: NetworkStats,
}

struct NetworkSample {
    rows: Vec<NetworkStats>,
    totals: Option<(u64, u64)>,
    rate: Option<(u64, u64)>,
}

impl NetworkSampler {
    fn sample(&mut self, links: Vec<Link>) -> NetworkSample {
        let mut totals = None;
        let mut rates = (0u64, 0u64);
        let mut measured = false;
        let mut seen = std::collections::HashSet::new();
        let mut rows = Vec::with_capacity(links.len());
        for link in links {
            seen.insert(link.row.interface_name.clone());
            // A tunnel layered on an already-counted physical interface duplicates traffic.
            if link.physical {
                let (received, transmitted) = totals.get_or_insert((0u64, 0u64));
                *received = received.saturating_add(link.row.rx_bytes);
                *transmitted = transmitted.saturating_add(link.row.tx_bytes);
            }
            if let Some(old) = self.previous.get(&link.row.interface_name) {
                if link.index != 0
                    && old.index == link.index
                    && link.row.rx_bytes >= old.rx
                    && link.row.tx_bytes >= old.tx
                {
                    let elapsed = link.at.duration_since(old.at).as_secs_f64();
                    if elapsed > 0.0 && link.physical {
                        rates.0 = rates
                            .0
                            .saturating_add(((link.row.rx_bytes - old.rx) as f64 / elapsed) as u64);
                        rates.1 = rates
                            .1
                            .saturating_add(((link.row.tx_bytes - old.tx) as f64 / elapsed) as u64);
                        measured = true;
                    }
                }
            }
            rows.push(link.row.clone());
            self.previous.insert(
                link.row.interface_name,
                NetBaseline {
                    index: link.index,
                    at: link.at,
                    rx: link.row.rx_bytes,
                    tx: link.row.tx_bytes,
                },
            );
        }
        self.previous.retain(|name, _| seen.contains(name));
        sort_networks(&mut rows);
        NetworkSample {
            rows,
            totals,
            rate: measured.then_some(rates),
        }
    }
}

fn disk_space(
    total: u64,
    free: u64,
    available: u64,
    block_size: u64,
) -> Option<(u64, u64, u64, u64)> {
    if block_size == 0 || total == 0 || free > total || available > free {
        return None;
    }
    let total = total.checked_mul(block_size)?;
    let used = total.checked_sub(free.checked_mul(block_size)?)?;
    let available = available.checked_mul(block_size)?;
    let reserved = total.checked_sub(used)?.checked_sub(available)?;
    Some((total, used, available, reserved))
}

fn mounted_disk_space(mount: &Path) -> Option<(u64, u64, u64, u64)> {
    let path = CString::new(mount.as_os_str().as_bytes()).ok()?;
    let mut stats = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: path is NUL-terminated and stats has space for a complete statvfs.
    if unsafe { libc::statvfs(path.as_ptr(), stats.as_mut_ptr()) } != 0 {
        return None;
    }
    // SAFETY: statvfs initialized the result on success.
    let stats = unsafe { stats.assume_init() };
    let size = if stats.f_frsize > 0 {
        stats.f_frsize
    } else {
        stats.f_bsize
    };
    disk_space(
        stats.f_blocks as u64,
        stats.f_bfree as u64,
        stats.f_bavail as u64,
        size as u64,
    )
}

#[cfg(test)]
fn parse_interface(line: &str) -> Option<NetworkStats> {
    let (name, values) = line.split_once(':')?;
    let values: Vec<u64> = values
        .split_whitespace()
        .filter_map(|value| value.parse().ok())
        .collect();
    if values.len() < 9 {
        return None;
    }
    Some(NetworkStats {
        interface_name: name.trim().to_string(),
        rx_bytes: values[0],
        tx_bytes: values[8],
        rx_packets: values[1],
        tx_packets: values[9.min(values.len() - 1)],
        is_active: false,
    })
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

fn has_recent_packets(received: u64, transmitted: u64) -> bool {
    received > 0 || transmitted > 0
}

fn sort_networks(networks: &mut [NetworkStats]) {
    networks.sort_by(|a, b| {
        b.is_active
            .cmp(&a.is_active)
            .then_with(|| a.interface_name.cmp(&b.interface_name))
    });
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
            let key = (
                disk.name.clone(),
                disk.file_system.clone(),
                disk.total_space,
            );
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
        let mut sys = System::new();
        sys.refresh_cpu_usage();
        // sysinfo needs two samples separated by its minimum interval before CPU
        // percentages are meaningful; otherwise the first dashboard paint shows 0%.
        std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
        sys.refresh_cpu_usage();
        let disks = Disks::new();
        let networks = Networks::new_with_refreshed_list();

        Self {
            sys,
            disks,
            networks,
            network_sampler: NetworkSampler::default(),
        }
    }

    pub fn collect_metrics(&mut self) -> Result<SystemMetrics, IpcError> {
        self.sys
            .refresh_cpu_specifics(CpuRefreshKind::nothing().with_cpu_usage().with_frequency());
        if self.sys.cpus().is_empty()
            || !self.sys.global_cpu_usage().is_finite()
            || self
                .sys
                .cpus()
                .iter()
                .any(|cpu| !cpu.cpu_usage().is_finite())
        {
            return Err(IpcError::new(
                "metrics_unavailable",
                "CPU metrics could not be read.",
            ));
        }
        // sysinfo only returns f_bavail. Read all three counters together below.
        self.disks
            .refresh_specifics(true, DiskRefreshKind::nothing());
        self.networks.refresh(true);
        let now = Instant::now();

        let os_name = System::name().unwrap_or_else(|| "Linux".to_string());
        let kernel_version = System::kernel_version().unwrap_or_else(|| "Unknown".to_string());
        let os_version = System::os_version().unwrap_or_else(|| "".to_string());
        let hostname = System::host_name().unwrap_or_else(|| "localhost".to_string());
        let uptime_secs = std::fs::read_to_string("/proc/uptime")
            .ok()
            .and_then(|value| crate::system::parse_uptime(&value))
            .ok_or_else(|| {
                IpcError::new("metrics_unavailable", "System uptime could not be read.")
            })?;

        let cpus = self.sys.cpus();
        let cpu_overall_usage = self.sys.global_cpu_usage();
        let cpu_threads = cpus.len();
        let cpu_physical_cores = self.sys.physical_core_count().filter(|count| *count > 0);

        let cpu_model = if let Some(cpu) = cpus.first() {
            cpu.brand().to_string()
        } else {
            "Unknown CPU".to_string()
        };

        let cpu_cores: Vec<CpuCoreInfo> = cpus
            .iter()
            .enumerate()
            .map(|(i, cpu)| CpuCoreInfo {
                name: format!("CPU {i}"),
                usage: cpu.cpu_usage(),
                frequency: cpu.frequency(),
            })
            .collect();

        // Read a fresh snapshot: a failed sysinfo refresh can leave old counters in place.
        let memory_error =
            || IpcError::new("metrics_unavailable", "Memory metrics could not be read.");
        let mem = crate::system::parse_meminfo(
            &std::fs::read_to_string("/proc/meminfo").map_err(|_| memory_error())?,
        );
        let field = |key: &str| mem.get(key).copied().ok_or_else(memory_error);
        let total_memory = field("MemTotal")?;
        let available_memory = field("MemAvailable")?;
        let free_memory = field("MemFree")?;
        let total_swap = field("SwapTotal")?;
        let free_swap = field("SwapFree")?;
        if total_memory == 0 {
            return Err(memory_error());
        }
        let used_memory = total_memory
            .checked_sub(available_memory)
            .ok_or_else(memory_error)?;
        let used_swap = total_swap.checked_sub(free_swap).ok_or_else(memory_error)?;

        let disks: Vec<DiskInfo> = self
            .disks
            .iter()
            .filter_map(|disk| {
                let file_system = disk.file_system().to_string_lossy().to_string();
                let mount = disk.mount_point();
                let (total_space, used_space, available_space, reserved_space) =
                    mounted_disk_space(mount)?;
                if mount != Path::new("/") && !is_real_filesystem(&file_system, total_space) {
                    return None;
                }
                let name = disk.name().to_string_lossy().to_string();
                Some(DiskInfo {
                    name: if name.trim().is_empty() {
                        file_system.clone()
                    } else {
                        name
                    },
                    mount_point: mount.to_string_lossy().to_string(),
                    total_space,
                    used_space,
                    available_space,
                    reserved_space,
                    file_system,
                    is_removable: disk.is_removable(),
                })
            })
            .collect();
        let disks = dedupe_disks(disks);

        let links: Vec<_> = self
            .networks
            .iter()
            .filter(|(name, _)| !is_ignored_interface(name))
            .map(|(name, net)| Link {
                index: std::fs::read_to_string(format!("/sys/class/net/{name}/ifindex"))
                    .ok()
                    .and_then(|v| v.trim().parse().ok())
                    .unwrap_or(0),
                at: now,
                physical: std::fs::symlink_metadata(format!("/sys/class/net/{name}/device"))
                    .is_ok(),
                row: NetworkStats {
                    interface_name: name.clone(),
                    rx_bytes: net.total_received(),
                    tx_bytes: net.total_transmitted(),
                    rx_packets: net.total_packets_received(),
                    tx_packets: net.total_packets_transmitted(),
                    is_active: has_recent_packets(
                        net.packets_received(),
                        net.packets_transmitted(),
                    ),
                },
            })
            .collect();
        let sample = self.network_sampler.sample(links);

        Ok(SystemMetrics {
            sampled_at_ms: crate::util::now_ms(),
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
            current_download_speed: sample.rate.map(|rate| rate.0),
            current_upload_speed: sample.rate.map(|rate| rate.1),
            total_received_bytes: sample.totals.map(|total| total.0),
            total_transmitted_bytes: sample.totals.map(|total| total.1),
            disks,
            networks: sample.rows,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn disk_space_separates_reserved_blocks_from_used_and_available() {
        assert_eq!(
            disk_space(10_000, 2730, 2323, 4096),
            Some((10_000 * 4096, 7270 * 4096, 2323 * 4096, 407 * 4096,))
        );
        assert_eq!(disk_space(100, 0, 0, 1), Some((100, 100, 0, 0)));
        assert_eq!(disk_space(0, 0, 0, 1), None);
        assert_eq!(disk_space(10, 11, 1, 1), None);
        assert_eq!(disk_space(10, 4, 5, 1), None);
        assert_eq!(disk_space(u64::MAX, 1, 1, 4096), None);
    }

    #[test]
    fn network_rates_use_individual_intervals_and_reset_only_affected_links() {
        let mut sampler = NetworkSampler::default();
        let start = Instant::now();
        let link = |id: u32, sec, bytes, physical| Link {
            index: id,
            at: start + Duration::from_secs(sec),
            physical,
            row: NetworkStats {
                interface_name: format!("net{id}"),
                rx_bytes: bytes,
                tx_bytes: bytes * 2,
                rx_packets: bytes,
                tx_packets: bytes,
                is_active: false,
            },
        };
        let first = sampler.sample(vec![link(1, 1, 300, true), link(2, 2, 50, true)]);
        assert_eq!(first.rate, None);
        let next = sampler.sample(vec![
            link(1, 4, 600, true),
            link(2, 4, 70, true),
            link(3, 4, 1_000_000, true),
        ]);
        assert_eq!(next.rate, Some((110, 220)));
        let reset = sampler.sample(vec![link(1, 5, 2, true), link(2, 5, 90, true)]);
        assert_eq!(reset.rate, Some((20, 40)));
        let back = sampler.sample(vec![link(1, 6, 5, true), link(3, 6, 2_000_000, true)]);
        assert_eq!(back.rate, Some((3, 6)));
        let mut replaced = link(1, 7, 1_000, true);
        replaced.index = 5;
        assert_eq!(sampler.sample(vec![replaced]).rate, None);
        assert_eq!(sampler.sample(vec![]).rate, None);
    }

    #[test]
    fn tunnel_traffic_is_visible_but_not_added_to_the_backing_link() {
        let mut sampler = NetworkSampler::default();
        let start = Instant::now();
        let interfaces = |at| {
            [("wlan0", true), ("tun0", false)]
                .into_iter()
                .map(|(name, physical)| Link {
                    at,
                    physical,
                    index: if physical { 1 } else { 2 },
                    row: parse_interface(&format!(
                        "{name}: {} 1 0 0 0 0 0 0 200 2 0 0 0 0 0 0",
                        if at == start { 0 } else { 100 }
                    ))
                    .unwrap(),
                })
                .collect()
        };
        sampler.sample(interfaces(start));
        let next = sampler.sample(interfaces(start + Duration::from_secs(2)));
        assert_eq!(next.rows.len(), 2);
        assert_eq!(next.totals, Some((100, 200)));
        assert_eq!(next.rate, Some((50, 0)));
        assert!(parse_interface("enp1: incomplete").is_none());
    }

    #[test]
    fn live_sample_uses_system_memory_and_real_disk_accounting() {
        let metrics = SystemTracker::new().collect_metrics().unwrap();
        assert!(metrics.total_memory > 0);
        assert!(metrics.used_memory <= metrics.total_memory);
        assert_eq!(metrics.cpu_threads, metrics.cpu_cores.len());
        assert!(metrics.cpu_threads > 0);
        assert!(metrics.current_download_speed.is_none());
        assert!(metrics.current_upload_speed.is_none());
        assert_eq!(
            metrics.used_memory,
            metrics.total_memory - metrics.available_memory
        );
        assert!(metrics
            .cpu_cores
            .iter()
            .all(|cpu| cpu.name.starts_with("CPU ")));
        for d in metrics.disks {
            assert_eq!(
                d.total_space,
                d.used_space + d.available_space + d.reserved_space
            );
        }
    }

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
    fn recent_packets_sort_before_idle_interfaces_with_large_totals() {
        let sample = |name: &str, total, rx, tx| NetworkStats {
            interface_name: name.to_string(),
            rx_bytes: 0,
            tx_bytes: 0,
            rx_packets: total,
            tx_packets: total,
            is_active: has_recent_packets(rx, tx),
        };
        let mut rows = [
            sample("eth0", 9_000, 0, 0),
            sample("wlan0", 10, 0, 1),
            sample("tun0", 15, 1, 0),
        ];
        sort_networks(&mut rows);
        assert_eq!(
            rows.map(|r| (r.interface_name, r.is_active)),
            [
                ("tun0".into(), true),
                ("wlan0".into(), true),
                ("eth0".into(), false),
            ]
        );
    }

    #[test]
    fn ram_authorization_failure_is_terminal() {
        assert!(ram_auth_result(Some(0), "").is_ok());
        for (code, expected) in [(126, "cancelled"), (127, "denied")] {
            let error = ram_auth_result(Some(code), "Error executing command").unwrap_err();
            assert!(error.contains(expected));
        }
        assert!(ram_auth_result(None, "").is_err());
        assert!(ram_auth_result(Some(1), "cache write failed").is_err());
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
            used_space: total / 2,
            available_space: total / 2,
            reserved_space: 0,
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
            vec![
                "/",
                "/home",
                "/boot/efi",
                "/var-quota",
                "/run/media/spark/SM"
            ]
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

fn ram_auth_result(code: Option<i32>, stderr: &str) -> Result<(), String> {
    match code {
        Some(0) => Ok(()),
        Some(126) => Err("RAM cleaning was cancelled.".into()),
        Some(127) => {
            Err("Administrator permission was denied or the helper could not start.".into())
        }
        _ if !stderr.trim().is_empty() => Err(stderr.trim().to_string()),
        _ => Err("Could not clear the system file caches.".into()),
    }
}

fn drop_file_caches() -> Result<(), String> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    const DROP_CACHES: &str = "/proc/sys/vm/drop_caches";
    const HELPER: &str = "/usr/bin/stacer-plus-clean-ram";
    if let Ok(mut file) = std::fs::OpenOptions::new().write(true).open(DROP_CACHES) {
        // SAFETY: sync takes no arguments and has no memory preconditions.
        unsafe { libc::sync() };
        return file.write_all(b"3\n").map_err(|error| error.to_string());
    }

    // Choose one method before authorization. A failure or cancellation is final.
    let output = if std::path::Path::new(HELPER).is_file() {
        Command::new("/usr/bin/pkexec")
            .arg(HELPER)
            .output()
            .map_err(|error| format!("Could not run the RAM helper: {error}"))?
    } else {
        // SAFETY: sync takes no arguments and has no memory preconditions.
        unsafe { libc::sync() };
        let mut child = Command::new("/usr/bin/pkexec")
            .args(["/usr/bin/tee", DROP_CACHES])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Failed to execute drop_caches: {}", e))?;
        let write = child
            .stdin
            .take()
            .ok_or("Could not open the RAM helper input.")?
            .write_all(b"3\n");
        let output = child
            .wait_with_output()
            .map_err(|e| format!("Failed to execute drop_caches: {}", e))?;
        if output.status.success() {
            write.map_err(|error| error.to_string())?;
        }
        output
    };
    ram_auth_result(
        output.status.code(),
        &String::from_utf8_lossy(&output.stderr),
    )
}

pub fn clean_ram_caches() -> Result<String, String> {
    let avail_before = get_available_memory_bytes();
    drop_file_caches()?;
    std::thread::sleep(std::time::Duration::from_millis(150));
    let avail_after = get_available_memory_bytes();
    let freed = avail_after.saturating_sub(avail_before);

    if freed > 1024 * 1024 {
        Ok(format!(
            "Successfully freed {} of RAM cache!",
            format_bytes(freed)
        ))
    } else {
        Ok(
            "File caches cleared. Available memory changed by less than 1 MiB or decreased."
                .to_string(),
        )
    }
}
