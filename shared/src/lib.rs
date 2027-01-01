use serde::{Deserialize, Serialize};

pub mod mirrors;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PackageSource {
    Rpm,
    Flatpak,
    Snap,
    Local,
}

impl PackageSource {
    pub fn key(self) -> &'static str {
        match self {
            Self::Rpm => "rpm",
            Self::Flatpak => "flatpak",
            Self::Snap => "snap",
            Self::Local => "local",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Rpm => "RPM",
            Self::Flatpak => "Flatpak",
            Self::Snap => "Snap",
            Self::Local => "Local",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UpdateAction {
    Rpm,
    DistUpgrade,
    Flatpak,
    Snap,
}

impl UpdateAction {
    pub fn source(self) -> PackageSource {
        match self {
            Self::Rpm | Self::DistUpgrade => PackageSource::Rpm,
            Self::Flatpak => PackageSource::Flatpak,
            Self::Snap => PackageSource::Snap,
        }
    }
}

pub fn rpm_target(id: &str) -> Option<String> {
    let mut parts = id.strip_prefix("rpm:")?.splitn(3, ':');
    let (name, arch, edition) = (parts.next()?, parts.next()?, parts.next()?);
    Some(format!("{name}.{arch}={edition}"))
}

pub fn rpm_remove_args(target: &str, clean: bool) -> Vec<String> {
    let mut args = vec![
        "--non-interactive".into(),
        "--no-refresh".into(),
        "remove".into(),
    ];
    args.push(
        if clean {
            "--clean-deps"
        } else {
            "--no-clean-deps"
        }
        .into(),
    );
    args.push(target.into());
    args
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum InstallReason {
    Explicit,
    Automatic,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceStatus {
    pub source: PackageSource,
    pub available: bool,
    pub version: Option<String>,
    pub detail: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledApp {
    /// RPM name:arch:edition or scoped Flatpak ref, never just the display name.
    pub id: String,
    pub name: String,
    pub display_name: String,
    pub summary: String,
    pub version: String,
    pub arch: Option<String>,
    pub source: PackageSource,
    pub installation: Option<String>,
    pub repository: Option<String>,
    pub size_bytes: u64,
    /// Unix timestamp in seconds, when the package manager exposes it.
    pub installed_at: Option<i64>,
    pub is_app: bool,
    #[serde(default)]
    pub install_reason: Option<InstallReason>,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub launcher_missing: bool,
    pub category: Option<String>,
    pub runtime: Option<String>,
    #[serde(default)]
    pub read_only: bool,
    pub protected: bool,
    pub protected_reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledPayload {
    pub items: Vec<InstalledApp>,
    pub sources: Vec<SourceStatus>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateItem {
    pub id: String,
    pub name: String,
    pub display_name: String,
    pub summary: String,
    pub current_version: Option<String>,
    pub available_version: Option<String>,
    pub arch: Option<String>,
    pub source: PackageSource,
    pub installation: Option<String>,
    pub repository: Option<String>,
    pub kind: Option<String>,
    pub security: bool,
    pub size_bytes: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdatesPayload {
    pub checked_at_ms: i64,
    pub items: Vec<UpdateItem>,
    pub sources: Vec<SourceStatus>,
    pub warnings: Vec<String>,
    #[serde(default)]
    pub incomplete_sources: Vec<PackageSource>,
    #[serde(default)]
    pub reboot_needed: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    pub os_name: String,
    pub os_version: Option<String>,
    pub os_pretty: String,
    pub kernel_version: String,
    pub desktop: Option<String>,
    pub gnome_version: Option<String>,
    pub hostname: String,
    pub installation: Option<Installation>,
    pub cpu_model: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Installation {
    pub timestamp_ms: i64,
    pub estimated: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IpcError {
    pub code: String,
    pub message: String,
    pub detail: Option<String>,
}

impl IpcError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            detail: None,
        }
    }

    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoveRequest {
    pub operation_id: String,
    /// Stable package id shown by the backend, never a raw command argument.
    pub id: String,
    pub remove_unused_deps: bool,
    pub delete_data: bool,
    #[serde(default)]
    pub reviewed_changes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateRequest {
    pub operation_id: String,
    pub action: UpdateAction,
    #[serde(default)]
    pub reviewed_plan: Option<UpdatePlan>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdatePlan {
    pub changes: Vec<String>,
    pub affected: usize,
    pub download_bytes: Option<u64>,
    pub reboot: bool,
    pub restart: bool,
    pub commands: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupRequest {
    pub operation_id: String,
    pub reviewed_plan: UpdatePlan,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RefreshRequest {
    pub operation_id: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityEntry {
    pub id: String,
    /// Unix timestamp in milliseconds.
    pub timestamp_ms: i64,
    pub action: String,
    pub target: String,
    pub display_name: String,
    pub source: PackageSource,
    pub success: bool,
    pub exit_code: Option<i32>,
    pub summary: String,
    pub log: Vec<String>,
    pub duration_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperationResult {
    pub operation_id: String,
    pub success: bool,
    pub exit_code: Option<i32>,
    pub title: String,
    pub summary: String,
    pub log: Vec<String>,
    pub duration_ms: u64,
    pub activity: ActivityEntry,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperationLog {
    pub operation_id: Option<String>,
    pub lines: Vec<String>,
    #[serde(default)]
    pub progress: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportResult {
    pub path: String,
    pub rows: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CpuCoreInfo {
    pub name: String,
    pub usage: f32,
    pub frequency: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskInfo {
    pub name: String,
    pub mount_point: String,
    pub total_space: u64,
    pub used_space: u64,
    pub available_space: u64,
    pub reserved_space: u64,
    pub file_system: String,
    pub is_removable: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkStats {
    pub interface_name: String,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub rx_packets: u64,
    pub tx_packets: u64,
    #[serde(default)]
    pub is_active: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UninstallSafety {
    pub level: String,
    pub label: String,
    pub detail: String,
}

impl UninstallSafety {
    pub fn for_app(app: &InstalledApp) -> Self {
        if app.read_only && !app.protected {
            Self {
                level: "unknown".into(),
                label: "Read only".into(),
                detail: app.protected_reason.clone().unwrap_or_default(),
            }
        } else if app.protected {
            Self {
                level: "unsafe".to_string(),
                label: "Protected".to_string(),
                detail: app.protected_reason.clone().unwrap_or_else(|| {
                    "System or package manager depends on this package.".to_string()
                }),
            }
        } else {
            Self {
                level: "unknown".to_string(),
                label: "Impact not checked".to_string(),
                detail: "Check the removal plan before uninstalling.".to_string(),
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemMetrics {
    pub sampled_at_ms: i64,
    pub os_name: String,
    pub kernel_version: String,
    pub os_version: String,
    pub hostname: String,
    pub uptime_secs: u64,
    pub cpu_model: String,
    pub cpu_brand: String,
    pub cpu_count: usize,
    pub cpu_physical_cores: Option<usize>,
    pub cpu_threads: usize,
    pub cpu_overall_usage: f32,
    pub cpu_cores: Vec<CpuCoreInfo>,
    pub total_memory: u64,
    pub used_memory: u64,
    pub free_memory: u64,
    pub available_memory: u64,
    pub total_swap: u64,
    pub used_swap: u64,
    pub free_swap: u64,
    pub current_download_speed: Option<u64>,
    pub current_upload_speed: Option<u64>,
    pub total_received_bytes: Option<u64>,
    pub total_transmitted_bytes: Option<u64>,
    pub disks: Vec<DiskInfo>,
    pub networks: Vec<NetworkStats>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessItem {
    pub pid: u32,
    pub name: String,
    pub cpu_usage: f32,
    pub memory_bytes: u64,
    pub virtual_memory_bytes: u64,
    pub user: String,
    pub status: String,
    pub run_time_secs: u64,
    pub cmd: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanFileItem {
    pub path: String,
    pub name: String,
    pub size_bytes: u64,
    pub is_directory: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanCategoryScan {
    pub id: String,
    pub name: String,
    pub description: String,
    pub file_count: usize,
    pub total_bytes: u64,
    pub items: Vec<CleanFileItem>,
    pub is_dangerous: bool,
}

pub const MAX_CLEAN_PATHS: usize = 2_000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanResult {
    pub category_id: String,
    pub success_count: usize,
    pub failed_count: usize,
    pub freed_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceItem {
    pub unit: String,
    pub load: String,
    pub active: String,
    pub sub: String,
    pub description: String,
    pub is_enabled: bool,
    #[serde(default)]
    pub unit_file_state: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupAppItem {
    pub file_path: String,
    pub name: String,
    pub comment: String,
    pub exec: String,
    pub enabled: bool,
    pub is_system_wide: bool,
    #[serde(default)]
    pub is_override: bool,
    #[serde(default)]
    pub delay_seconds: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupAppEdit {
    pub file_path: String,
    pub name: String,
    pub exec: String,
    pub comment: String,
    pub delay_seconds: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DistUpgradeRequest {
    pub operation_id: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotItem {
    pub id: u32,
    pub snapshot_type: String,
    pub date: String,
    pub user: String,
    pub cleanup: String,
    pub description: String,
    pub is_active: bool,
    #[serde(default)]
    pub is_default: bool,
    #[serde(default)]
    pub can_rollback: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotRequest {
    pub operation_id: String,
    pub id: u32,
}

#[cfg(test)]
mod safety_tests {
    use super::*;

    fn app(source: PackageSource, is_app: bool, protected: bool) -> InstalledApp {
        InstalledApp {
            id: "rpm:demo".to_string(),
            name: "demo".to_string(),
            display_name: "Demo".to_string(),
            summary: String::new(),
            version: "1.0".to_string(),
            arch: None,
            source,
            installation: None,
            repository: None,
            size_bytes: 0,
            installed_at: None,
            is_app,
            install_reason: None,
            aliases: Vec::new(),
            launcher_missing: false,
            category: None,
            runtime: None,
            read_only: false,
            protected,
            protected_reason: protected.then(|| "Core package".to_string()),
        }
    }

    #[test]
    fn protected_packages_are_marked_unsafe() {
        let safety = UninstallSafety::for_app(&app(PackageSource::Rpm, true, true));
        assert_eq!(safety.level, "unsafe");
        assert_eq!(safety.label, "Protected");
        assert_eq!(safety.detail, "Core package");
    }

    #[test]
    fn packages_without_launchers_are_not_classified_as_risky() {
        let safety = UninstallSafety::for_app(&app(PackageSource::Rpm, false, false));
        assert_eq!(safety.level, "unknown");
    }

    #[test]
    fn a_desktop_launcher_does_not_guarantee_a_safe_removal() {
        let rpm_app = UninstallSafety::for_app(&app(PackageSource::Rpm, true, false));
        assert_eq!(rpm_app.level, "unknown");

        let flatpak = UninstallSafety::for_app(&app(PackageSource::Flatpak, true, false));
        assert_ne!(flatpak.level, "safe");
    }
}
