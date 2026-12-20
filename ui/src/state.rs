use gloo_timers::callback::Timeout;
use gloo_timers::future::TimeoutFuture;
use leptos::prelude::*;
use leptos::task::spawn_local;
use stacer_plus_shared::{
    ActivityEntry, CleanCategoryScan, IpcError, InstalledApp, InstalledPayload, OperationLog,
    Overview, PackageSource, ProcessItem, ServiceItem, SnapshotItem, StartupAppItem,
    SystemMetrics, UpdatesPayload,
};

use crate::bridge;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Route {
    Dashboard,
    Cleaner,
    Startup,
    Services,
    Processes,
    Resources,
    Installed,
    Updates,
    Snapshots,
    Activity,
}

impl Route {
    pub fn key(self) -> &'static str {
        match self {
            Self::Dashboard => "dashboard",
            Self::Cleaner => "cleaner",
            Self::Startup => "startup",
            Self::Services => "services",
            Self::Processes => "processes",
            Self::Resources => "resources",
            Self::Installed => "installed",
            Self::Updates => "updates",
            Self::Snapshots => "snapshots",
            Self::Activity => "activity",
        }
    }

    pub fn from_key(value: &str) -> Option<Self> {
        match value {
            "dashboard" | "overview" => Some(Self::Dashboard),
            "cleaner" => Some(Self::Cleaner),
            "startup" => Some(Self::Startup),
            "services" => Some(Self::Services),
            "processes" => Some(Self::Processes),
            "resources" => Some(Self::Resources),
            "installed" => Some(Self::Installed),
            "updates" => Some(Self::Updates),
            "snapshots" => Some(Self::Snapshots),
            "activity" => Some(Self::Activity),
            _ => None,
        }
    }
}

#[derive(Clone, PartialEq)]
pub enum Load<T> {
    Loading,
    Ready(T),
    Failed(IpcError),
}

#[derive(Clone, PartialEq, Debug)]
pub enum HelpKind {
    Shortcuts,
    About,
}

#[derive(Clone, PartialEq)]
pub enum PendingDialog {
    Remove(InstalledApp),
    Update { source: PackageSource, count: usize },
    Refresh,
    Rollback(SnapshotItem),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ToastTone {
    Success,
    Error,
    Info,
}

impl ToastTone {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Error => "error",
            Self::Info => "info",
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Toast {
    pub id: u64,
    pub message: String,
    pub tone: ToastTone,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Theme {
    Light,
    Dark,
}

impl Theme {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    pub fn toggled(self) -> Self {
        match self {
            Self::Light => Self::Dark,
            Self::Dark => Self::Light,
        }
    }
}

#[derive(Clone, Copy)]
pub struct AppState {
    pub route: RwSignal<Route>,
    pub overview: RwSignal<Load<Overview>>,
    pub metrics: RwSignal<Load<SystemMetrics>>,
    pub cleaner: RwSignal<Load<Vec<CleanCategoryScan>>>,
    pub cleaner_busy: RwSignal<bool>,
    pub processes: RwSignal<Load<Vec<ProcessItem>>>,
    pub services: RwSignal<Load<Vec<ServiceItem>>>,
    pub startup: RwSignal<Load<Vec<StartupAppItem>>>,
    pub installed: RwSignal<Load<InstalledPayload>>,
    pub largest: RwSignal<Load<Vec<InstalledApp>>>,
    pub updates: RwSignal<Load<UpdatesPayload>>,
    pub snapshots: RwSignal<Load<Vec<SnapshotItem>>>,
    pub activity: RwSignal<Load<Vec<ActivityEntry>>>,
    pub refreshing: RwSignal<bool>,
    pub toast: RwSignal<Option<Toast>>,
    pub pending: RwSignal<Option<PendingDialog>>,
    pub help: RwSignal<Option<HelpKind>>,
    pub theme: RwSignal<Theme>,
    pub clear_activity_confirm: RwSignal<bool>,
}

impl AppState {
    pub fn new() -> Self {
        let theme = stored_theme().unwrap_or_else(|| {
            if system_prefers_dark() {
                Theme::Dark
            } else {
                Theme::Light
            }
        });
        Self {
            route: RwSignal::new(Route::Dashboard),
            overview: RwSignal::new(Load::Loading),
            metrics: RwSignal::new(Load::Loading),
            cleaner: RwSignal::new(Load::Loading),
            cleaner_busy: RwSignal::new(false),
            processes: RwSignal::new(Load::Loading),
            services: RwSignal::new(Load::Loading),
            startup: RwSignal::new(Load::Loading),
            installed: RwSignal::new(Load::Loading),
            largest: RwSignal::new(Load::Loading),
            updates: RwSignal::new(Load::Loading),
            snapshots: RwSignal::new(Load::Loading),
            activity: RwSignal::new(Load::Loading),
            refreshing: RwSignal::new(false),
            toast: RwSignal::new(None),
            pending: RwSignal::new(None),
            help: RwSignal::new(None),
            theme: RwSignal::new(theme),
            clear_activity_confirm: RwSignal::new(false),
        }
    }

    pub fn bootstrap(self) {
        self.apply_theme(self.theme.get_untracked());
        self.load_all(false);
        self.start_metrics_poll();
    }

    fn start_metrics_poll(self) {
        spawn_local(async move {
            loop {
                // Delay first tick because bootstrap() already calls load_all(false).
                TimeoutFuture::new(2_000).await;
                if let Ok(metrics) = fetch_metrics().await {
                    self.metrics.set(Load::Ready(metrics));
                } else if !matches!(self.metrics.get_untracked(), Load::Ready(_)) {
                    self.metrics
                        .set(Load::Failed(IpcError::new(
                            "metrics_failed",
                            "Live system metrics are unavailable.",
                        )));
                }
            }
        });
    }

    pub fn apply_theme(self, theme: Theme) {
        if let Some(root) = web_sys::window()
            .and_then(|window| window.document())
            .and_then(|document| document.document_element())
        {
            let _ = root.set_attribute("data-theme", theme.as_str());
        }
        if let Some(storage) = web_sys::window()
            .and_then(|window| window.local_storage().ok().flatten())
        {
            let _ = storage.set_item("stacer-plus-theme", theme.as_str());
        }
    }

    pub fn toggle_theme(self) {
        let next = self.theme.get_untracked().toggled();
        self.theme.set(next);
        self.apply_theme(next);
    }

    pub fn navigate(self, route: Route) {
        self.route.set(route);
        match route {
            Route::Cleaner if matches!(self.cleaner.get_untracked(), Load::Loading) => {
                self.reload_cleaner();
            }
            Route::Startup if matches!(self.startup.get_untracked(), Load::Loading) => {
                self.reload_startup();
            }
            Route::Services if matches!(self.services.get_untracked(), Load::Loading) => {
                self.reload_services();
            }
            Route::Processes if matches!(self.processes.get_untracked(), Load::Loading) => {
                self.reload_processes();
            }
            Route::Installed if matches!(self.installed.get_untracked(), Load::Loading) => {
                self.reload_installed();
            }
            Route::Updates if matches!(self.updates.get_untracked(), Load::Loading) => {
                self.reload_updates();
            }
            Route::Snapshots if matches!(self.snapshots.get_untracked(), Load::Loading) => {
                self.reload_snapshots();
            }
            _ => {}
        }
    }

    pub fn toast(self, message: impl Into<String>, tone: ToastTone) {
        static TOAST_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let id = TOAST_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.toast.set(Some(Toast {
            id,
            message: message.into(),
            tone,
        }));
        let timeout = Timeout::new(4_600, move || {
            if self.toast.get_untracked().map(|toast| toast.id) == Some(id) {
                self.toast.set(None);
            }
        });
        timeout.forget();
    }

    /// Refreshes the fast dashboard data (overview, activity and live metrics)
    /// together. Package and update scans stay on demand so they never block
    /// the first paint.
    pub fn load_all(self, announce: bool) {
        self.refreshing.set(true);
        spawn_local(async move {
            let (overview, activity, metrics) =
                futures::join!(fetch_overview(), fetch_activity(), fetch_metrics());
            let mut first_error: Option<String> = None;
            let mut note_error = |error: &IpcError| {
                if first_error.is_none() {
                    first_error = Some(error.message.clone());
                }
            };
            apply_result(self.overview, overview, &mut note_error);
            apply_result(self.activity, activity, &mut note_error);
            apply_result(self.metrics, metrics, &mut note_error);
            if matches!(self.cleaner.get_untracked(), Load::Ready(_)) {
                self.reload_cleaner();
            }
            if matches!(self.startup.get_untracked(), Load::Ready(_)) {
                self.reload_startup();
            }
            if matches!(self.services.get_untracked(), Load::Ready(_)) {
                self.reload_services();
            }
            if matches!(self.processes.get_untracked(), Load::Ready(_)) {
                self.reload_processes();
            }
            self.refreshing.set(false);
            if announce {
                match first_error {
                    Some(message) => self.toast(message, ToastTone::Error),
                    None => self.toast("Metrics refreshed.", ToastTone::Success),
                }
            }
        });
        self.reload_largest();
    }

    pub fn reload_largest(self) {
        spawn_local(async move {
            match fetch_largest().await {
                Ok(items) => self.largest.set(Load::Ready(items)),
                Err(error) => {
                    if !matches!(self.largest.get_untracked(), Load::Ready(_)) {
                        self.largest.set(Load::Failed(error));
                    }
                }
            }
        });
    }

    pub fn reload_snapshots(self) {
        self.snapshots.set(Load::Loading);
        spawn_local(async move {
            let result = bridge::call("list_snapshots", bridge::empty_args()).await;
            self.snapshots.set(match result {
                Ok(value) => Load::Ready(value),
                Err(error) => Load::Failed(error),
            });
        });
    }

    pub fn reload_overview(self) {
        self.overview.set(Load::Loading);
        spawn_local(async move {
            let result = fetch_overview().await;
            self.overview.set(match result {
                Ok(value) => Load::Ready(value),
                Err(error) => Load::Failed(error),
            });
        });
    }

    pub fn reload_installed(self) {
        self.installed.set(Load::Loading);
        spawn_local(async move {
            let result = fetch_installed().await;
            self.installed.set(match result {
                Ok(value) => Load::Ready(value),
                Err(error) => Load::Failed(error),
            });
        });
    }

    pub fn reload_updates(self) {
        self.updates.set(Load::Loading);
        spawn_local(async move {
            let result = fetch_updates().await;
            self.updates.set(match result {
                Ok(value) => Load::Ready(value),
                Err(error) => Load::Failed(error),
            });
        });
    }

    pub fn reload_activity(self) {
        spawn_local(async move {
            if let Ok(entries) = fetch_activity().await {
                self.activity.set(Load::Ready(entries));
            }
        });
    }

    pub fn reload_metrics(self) {
        self.metrics.set(Load::Loading);
        spawn_local(async move {
            let result = fetch_metrics().await;
            self.metrics.set(match result {
                Ok(value) => Load::Ready(value),
                Err(error) => Load::Failed(error),
            });
        });
    }

    pub fn reload_cleaner(self) {
        if self.cleaner_busy.get_untracked() {
            return;
        }
        self.cleaner.set(Load::Loading);
        spawn_local(async move {
            let result = bridge::call("scan_cleaner", bridge::empty_args()).await;
            self.cleaner.set(match result {
                Ok(value) => Load::Ready(value),
                Err(error) => Load::Failed(error),
            });
        });
    }

    pub fn reload_startup(self) {
        spawn_local(async move {
            let result = fetch_startup().await;
            if result.is_ok() || !matches!(self.startup.get_untracked(), Load::Ready(_)) {
                self.startup.set(match result {
                    Ok(value) => Load::Ready(value),
                    Err(error) => Load::Failed(error),
                });
            }
        });
    }

    pub fn reload_services(self) {
        spawn_local(async move {
            let result = fetch_services().await;
            if result.is_ok() || !matches!(self.services.get_untracked(), Load::Ready(_)) {
                self.services.set(match result {
                    Ok(value) => Load::Ready(value),
                    Err(error) => Load::Failed(error),
                });
            }
        });
    }

    pub fn reload_processes(self) {
        spawn_local(async move {
            let result = fetch_processes().await;
            if result.is_ok() || !matches!(self.processes.get_untracked(), Load::Ready(_)) {
                self.processes.set(match result {
                    Ok(value) => Load::Ready(value),
                    Err(error) => Load::Failed(error),
                });
            }
        });
    }
}

pub async fn fetch_metrics() -> Result<SystemMetrics, IpcError> {
    bridge::call("get_system_metrics", bridge::empty_args()).await
}

async fn fetch_startup() -> Result<Vec<StartupAppItem>, IpcError> {
    bridge::call("get_startup_apps", bridge::empty_args()).await
}

async fn fetch_services() -> Result<Vec<ServiceItem>, IpcError> {
    bridge::call("get_services", bridge::empty_args()).await
}

pub async fn fetch_processes() -> Result<Vec<ProcessItem>, IpcError> {
    bridge::call("get_processes", bridge::empty_args()).await
}

fn apply_result<T: Clone + PartialEq + Send + Sync + 'static>(
    signal: RwSignal<Load<T>>,
    result: Result<T, IpcError>,
    on_error: &mut impl FnMut(&IpcError),
) {
    match result {
        Ok(value) => signal.set(Load::Ready(value)),
        Err(error) => {
            if matches!(signal.get_untracked(), Load::Ready(_)) {
                on_error(&error);
            } else {
                signal.set(Load::Failed(error));
            }
        }
    }
}

async fn fetch_overview() -> Result<Overview, IpcError> {
    bridge::call("get_overview", bridge::empty_args()).await
}

async fn fetch_installed() -> Result<InstalledPayload, IpcError> {
    bridge::call("list_installed", bridge::empty_args()).await
}

async fn fetch_largest() -> Result<Vec<InstalledApp>, IpcError> {
    bridge::call("list_largest", bridge::empty_args()).await
}

async fn fetch_updates() -> Result<UpdatesPayload, IpcError> {
    bridge::call("list_updates", bridge::empty_args()).await
}

async fn fetch_activity() -> Result<Vec<ActivityEntry>, IpcError> {
    bridge::call("list_activity", bridge::empty_args()).await
}

pub async fn fetch_operation_log() -> Result<OperationLog, IpcError> {
    bridge::call("get_operation_log", bridge::empty_args()).await
}

fn stored_theme() -> Option<Theme> {
    let storage = web_sys::window()?.local_storage().ok()??;
    match storage.get_item("stacer-plus-theme").ok()??.as_str() {
        "light" => Some(Theme::Light),
        "dark" => Some(Theme::Dark),
        _ => None,
    }
}

fn system_prefers_dark() -> bool {
    web_sys::window()
        .and_then(|window| window.match_media("(prefers-color-scheme: dark)").ok().flatten())
        .map(|query| query.matches())
        .unwrap_or(false)
}
