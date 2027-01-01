use gloo_timers::callback::Timeout;
use gloo_timers::future::TimeoutFuture;
use leptos::prelude::*;
use leptos::task::spawn_local;
use stacer_plus_shared::{
    ActivityEntry, CleanCategoryScan, InstalledApp, InstalledPayload, IpcError, OperationLog,
    Overview, PackageSource, ProcessItem, ServiceItem, SnapshotItem, StartupAppItem, SystemMetrics,
    UpdatesPayload,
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

#[derive(Clone)]
pub struct LastSample<T> {
    pub data: Option<T>,
    pub error: Option<IpcError>,
}

impl<T> LastSample<T> {
    fn record(&mut self, result: Result<T, IpcError>) {
        match result {
            Ok(data) => {
                self.data = Some(data);
                self.error = None;
            }
            Err(error) => self.error = Some(error),
        }
    }
}

#[test]
fn failed_metrics_preserve_only_the_last_success_until_recovery() {
    let mut metrics = LastSample {
        data: None,
        error: None,
    };
    let failure = IpcError::new("metrics_failed", "Cannot sample");
    metrics.record(Err(failure.clone()));
    assert!(metrics.data.is_none());
    assert_eq!(metrics.error.as_ref(), Some(&failure));
    metrics.record(Ok(42));
    assert!(metrics.error.is_none());
    metrics.record(Err(failure.clone()));
    metrics.record(Err(failure));
    assert_eq!(metrics.data, Some(42));
    assert!(metrics.error.is_some());
    metrics.record(Ok(71));
    assert_eq!(metrics.data, Some(71));
    assert!(metrics.error.is_none());
}

#[derive(Clone, PartialEq, Debug)]
pub enum HelpKind {
    Shortcuts,
    About,
}

#[derive(Clone, PartialEq)]
pub enum PendingDialog {
    Remove(InstalledApp),
    Update {
        action: stacer_plus_shared::UpdateAction,
        visible: usize,
        listed: usize,
    },
    Cleanup,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InstalledScope {
    All,
    Apps,
    Tools,
    Components,
    Runtimes,
    Launchers,
    Leftovers,
    Explicit,
    Automatic,
    Protected,
}

impl InstalledScope {
    pub fn includes(self, app: &InstalledApp) -> bool {
        use stacer_plus_shared::InstallReason;
        match self {
            Self::All => true,
            Self::Apps => {
                app.is_app && !Self::Launchers.includes(app) && !Self::Leftovers.includes(app)
            }
            Self::Tools => {
                !app.is_app
                    && (app.source == PackageSource::Rpm
                        || (app.source == PackageSource::Snap && !app.protected))
            }
            Self::Components => app.source == PackageSource::Rpm && !app.is_app,
            Self::Runtimes => {
                !app.is_app
                    && (app.source == PackageSource::Flatpak
                        || (app.source == PackageSource::Snap && app.protected))
            }
            Self::Launchers => {
                app.source == PackageSource::Local
                    && !Self::Leftovers.includes(app)
                    && (app.launcher_missing || !app.is_app)
            }
            Self::Leftovers => {
                app.source == PackageSource::Local && app.id.starts_with("local-residue:")
            }
            Self::Explicit => {
                app.source == PackageSource::Rpm
                    && app.install_reason == Some(InstallReason::Explicit)
            }
            Self::Automatic => {
                app.source == PackageSource::Rpm
                    && app.install_reason == Some(InstallReason::Automatic)
            }
            Self::Protected => app.protected,
        }
    }
}

#[derive(Clone, Copy)]
pub struct AppState {
    pub installed_scope: RwSignal<InstalledScope>,
    installed_scan: RwSignal<u64>,
    updates_scan: RwSignal<u64>,
    pub route: RwSignal<Route>,
    pub overview: RwSignal<Load<Overview>>,
    pub metrics: RwSignal<LastSample<SystemMetrics>>,
    pub metrics_busy: RwSignal<bool>,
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
            installed_scope: RwSignal::new(InstalledScope::All),
            installed_scan: RwSignal::new(0),
            updates_scan: RwSignal::new(0),
            overview: RwSignal::new(Load::Loading),
            metrics: RwSignal::new(LastSample {
                data: None,
                error: None,
            }),
            metrics_busy: RwSignal::new(false),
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
        self.load_dashboard(false);
        self.load_largest(false);
        self.start_metrics_poll();
    }

    fn start_metrics_poll(self) {
        spawn_local(async move {
            loop {
                // The dashboard already requested the first sample.
                TimeoutFuture::new(2_000).await;
                self.reload_metrics();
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
        if let Some(storage) =
            web_sys::window().and_then(|window| window.local_storage().ok().flatten())
        {
            let _ = storage.set_item("stacer-plus-theme", theme.as_str());
        }
    }

    pub fn toggle_theme(self) {
        let next = self.theme.get_untracked().toggled();
        self.theme.set(next);
        self.apply_theme(next);
    }

    pub fn browse(self, scope: InstalledScope) {
        self.navigate(Route::Installed);
        self.installed_scope.set(scope);
    }

    pub fn navigate(self, route: Route) {
        if route == Route::Installed {
            self.installed_scope.set(InstalledScope::All);
        }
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
            Route::Installed if !matches!(self.installed.get_untracked(), Load::Ready(_)) => {
                self.reload_installed();
            }
            Route::Updates if !matches!(self.updates.get_untracked(), Load::Ready(_)) => {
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

    pub fn load_all(self, announce: bool) {
        self.reload_installed();
        self.reload_updates();
        self.reload_snapshots();
        self.reload_largest();
        self.load_dashboard(announce);
    }

    fn load_dashboard(self, announce: bool) {
        self.refreshing.set(true);
        spawn_local(async move {
            let (overview, activity, metrics_error) =
                futures::join!(fetch_overview(), fetch_activity(), self.refresh_metrics());
            let mut first_error: Option<String> = None;
            let mut note_error = |error: &IpcError| {
                if first_error.is_none() {
                    first_error = Some(error.message.clone());
                }
            };
            apply_result(self.overview, overview, &mut note_error);
            self.activity.set(match activity {
                Ok(entries) => Load::Ready(entries),
                Err(error) => {
                    note_error(&error);
                    Load::Failed(error)
                }
            });
            if let Some(error) = metrics_error {
                note_error(&error);
            }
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
    }

    pub fn reload_largest(self) {
        self.load_largest(true);
    }

    fn load_largest(self, force: bool) {
        spawn_local(async move {
            match fetch_largest(force).await {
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
        let scan = self.installed_scan.get_untracked() + 1;
        self.installed_scan.set(scan);
        self.installed.set(Load::Loading);
        spawn_local(async move {
            let result = fetch_installed().await;
            if self.installed_scan.get_untracked() != scan {
                return;
            }
            self.installed.set(match result {
                Ok(value) => Load::Ready(value),
                Err(error) => Load::Failed(error),
            });
        });
    }

    pub fn reload_updates(self) {
        let scan = self.updates_scan.get_untracked() + 1;
        self.updates_scan.set(scan);
        self.updates.set(Load::Loading);
        spawn_local(async move {
            let result = fetch_updates().await;
            if self.updates_scan.get_untracked() != scan {
                return;
            }
            self.updates.set(match result {
                Ok(value) => Load::Ready(value),
                Err(error) => Load::Failed(error),
            });
        });
    }

    pub fn reload_activity(self) {
        spawn_local(async move {
            self.activity.set(match fetch_activity().await {
                Ok(entries) => Load::Ready(entries),
                Err(error) => Load::Failed(error),
            });
        });
    }

    pub fn reload_metrics(self) {
        spawn_local(async move {
            self.refresh_metrics().await;
        });
    }

    async fn refresh_metrics(self) -> Option<IpcError> {
        // Poll, manual refresh and Refresh all share a single in-flight sample.
        if self.metrics_busy.get_untracked() {
            return None;
        }
        self.metrics_busy.set(true);
        let result = fetch_metrics().await;
        let error = result.as_ref().err().cloned();
        self.metrics.update(|metrics| metrics.record(result));
        self.metrics_busy.set(false);
        error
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
            self.services.set(match fetch_services().await {
                Ok(value) => Load::Ready(value),
                Err(error) => Load::Failed(error),
            });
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

async fn fetch_largest(force: bool) -> Result<Vec<InstalledApp>, IpcError> {
    #[derive(serde::Serialize)]
    struct LargestArgs {
        force: bool,
    }
    bridge::call("list_largest", bridge::args(&LargestArgs { force })).await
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
        .and_then(|window| {
            window
                .match_media("(prefers-color-scheme: dark)")
                .ok()
                .flatten()
        })
        .map(|query| query.matches())
        .unwrap_or(false)
}
