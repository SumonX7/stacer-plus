use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PackageSource {
    Rpm,
    Flatpak,
    Snap,
}

impl PackageSource {
    pub fn key(self) -> &'static str {
        match self {
            Self::Rpm => "rpm",
            Self::Flatpak => "flatpak",
            Self::Snap => "snap",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Rpm => "RPM",
            Self::Flatpak => "Flatpak",
            Self::Snap => "Snap",
        }
    }

    pub fn install_hint(self) -> &'static str {
        match self {
            Self::Rpm => "zypper install",
            Self::Flatpak => "flatpak install",
            Self::Snap => "snap install",
        }
    }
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
    /// Stable id. Examples: `rpm:firefox`, `flatpak:system:org.mozilla.firefox`, `snap:code`.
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
    pub category: Option<String>,
    pub runtime: Option<String>,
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
    pub items: Vec<UpdateItem>,
    pub sources: Vec<SourceStatus>,
    pub warnings: Vec<String>,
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
    pub uptime_seconds: u64,
    pub cpu_model: String,
    pub cpu_cores: u32,
    pub memory_total_bytes: u64,
    pub memory_available_bytes: u64,
    pub swap_total_bytes: u64,
    pub disk_total_bytes: u64,
    pub disk_used_bytes: u64,
    pub disk_free_bytes: u64,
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
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateRequest {
    pub operation_id: String,
    pub source: PackageSource,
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
    pub available_space: u64,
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
        if app.protected {
            Self {
                level: "unsafe".to_string(),
                label: "Unsafe to uninstall".to_string(),
                detail: app.protected_reason.clone().unwrap_or_else(|| {
                    "System or package manager depends on this package.".to_string()
                }),
            }
        } else if app.source == PackageSource::Rpm && !app.is_app {
            Self {
                level: "caution".to_string(),
                label: "Use caution".to_string(),
                detail: "System package or library. Other packages may depend on it.".to_string(),
            }
        } else {
            Self {
                level: "safe".to_string(),
                label: "Safe to uninstall".to_string(),
                detail: "Application package. Removing it will not touch core system components."
                    .to_string(),
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemMetrics {
    pub os_name: String,
    pub kernel_version: String,
    pub os_version: String,
    pub hostname: String,
    pub uptime_secs: u64,
    pub cpu_model: String,
    pub cpu_brand: String,
    pub cpu_count: usize,
    pub cpu_physical_cores: usize,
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
    pub current_download_speed: u64,
    pub current_upload_speed: u64,
    pub total_received_bytes: u64,
    pub total_transmitted_bytes: u64,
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
            category: None,
            runtime: None,
            protected,
            protected_reason: protected.then(|| "Core package".to_string()),
        }
    }

    #[test]
    fn protected_packages_are_marked_unsafe() {
        let safety = UninstallSafety::for_app(&app(PackageSource::Rpm, true, true));
        assert_eq!(safety.level, "unsafe");
        assert_eq!(safety.label, "Unsafe to uninstall");
        assert_eq!(safety.detail, "Core package");
    }

    #[test]
    fn non_application_system_packages_are_caution() {
        let safety = UninstallSafety::for_app(&app(PackageSource::Rpm, false, false));
        assert_eq!(safety.level, "caution");
        assert_eq!(safety.label, "Use caution");
    }

    #[test]
    fn desktop_apps_and_flatpaks_are_safe() {
        let rpm_app = UninstallSafety::for_app(&app(PackageSource::Rpm, true, false));
        assert_eq!(rpm_app.level, "safe");
        assert_eq!(rpm_app.label, "Safe to uninstall");

        let flatpak = UninstallSafety::for_app(&app(PackageSource::Flatpak, true, false));
        assert_eq!(flatpak.level, "safe");
    }
}
