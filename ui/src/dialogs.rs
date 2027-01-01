use std::cell::Cell;
use std::rc::Rc;

use gloo_timers::future::TimeoutFuture;
use leptos::html;
use leptos::prelude::*;
use leptos::task::{spawn_local, spawn_local_scoped_with_cancellation};
use serde::Serialize;
use stacer_plus_shared::{
    CleanupRequest, IpcError, OperationResult, PackageSource, RefreshRequest, RemoveRequest,
    SnapshotRequest, UpdateAction, UpdatePlan, UpdateRequest, UpdatesPayload,
};
use wasm_bindgen::JsValue;

use crate::bridge;
use crate::components::Spinner;
use crate::format::now_ms;
use crate::icons::{Icon, Logo};
use crate::state::{fetch_operation_log, AppState, HelpKind, Load, PendingDialog, ToastTone};

#[derive(Serialize)]
struct RequestArgs<T> {
    request: T,
}

#[derive(Serialize)]
struct PreviewArgs {
    action: UpdateAction,
}

#[derive(Serialize)]
#[serde(untagged)]
enum ReviewedRequest {
    Update(UpdateRequest),
    Cleanup(CleanupRequest),
}

#[cfg(test)]
mod update_tests {
    use super::*;
    use stacer_plus_shared::{SourceStatus, UpdateAction, UpdatePlan, UpdatesPayload};

    fn update(action: UpdateAction) -> PendingDialog {
        PendingDialog::Update {
            action,
            visible: 1,
            listed: 3,
        }
    }

    #[test]
    fn incomplete_scans_only_block_their_own_actions() {
        let scan = Load::Ready(UpdatesPayload {
            checked_at_ms: 1,
            sources: [
                PackageSource::Rpm,
                PackageSource::Snap,
                PackageSource::Flatpak,
            ]
            .map(|source| SourceStatus {
                source,
                available: true,
                version: None,
                detail: None,
            })
            .into(),
            items: Vec::new(),
            warnings: vec!["Unrelated warning".into()],
            incomplete_sources: vec![PackageSource::Rpm, PackageSource::Flatpak],
            reboot_needed: Some(true),
        });
        for action in [
            UpdateAction::Rpm,
            UpdateAction::DistUpgrade,
            UpdateAction::Flatpak,
        ] {
            assert!(!update(action).scan_allows(&scan));
        }
        assert!(!PendingDialog::Cleanup.scan_allows(&scan));
        assert!(update(UpdateAction::Snap).scan_allows(&scan));
        assert!(!update(UpdateAction::Snap).scan_allows(&Load::Loading));
    }

    #[test]
    fn only_a_complete_review_can_be_submitted_even_after_a_plan_change() {
        assert!(Phase::Idle.reviewed_plan().is_none());
        assert!(Phase::Planning { changed: false }.reviewed_plan().is_none());
        assert!(Phase::Running.reviewed_plan().is_none());
        assert!(Phase::Failed {
            message: "retry".into(),
            result: None
        }
        .reviewed_plan()
        .is_none());
        let plan = UpdatePlan {
            changes: vec!["Upgrade demo".into(), "Vendor change demo".into()],
            affected: 1,
            download_bytes: Some(0),
            reboot: true,
            restart: false,
            commands: vec!["example command".into()],
        };
        for changed in [false, true] {
            let review = Phase::Review {
                plan: plan.clone(),
                changed,
            };
            assert_eq!(review.reviewed_plan(), Some(plan.clone()));
        }
        for incomplete in [
            UpdatePlan {
                affected: 0,
                ..plan.clone()
            },
            UpdatePlan {
                affected: 3,
                ..plan.clone()
            },
            UpdatePlan {
                changes: vec!["Upgrade demo".into(), "  ".into()],
                ..plan.clone()
            },
            UpdatePlan {
                commands: vec!["command".into(), "\n".into()],
                ..plan.clone()
            },
            UpdatePlan {
                changes: vec![],
                ..plan.clone()
            },
            UpdatePlan {
                changes: vec!["  ".into()],
                ..plan.clone()
            },
            UpdatePlan {
                commands: vec!["\n".into()],
                ..plan.clone()
            },
            UpdatePlan {
                commands: vec![],
                ..plan
            },
        ] {
            assert!(Phase::Review {
                plan: incomplete,
                changed: false
            }
            .reviewed_plan()
            .is_none());
        }
    }

    #[test]
    fn submissions_preserve_the_plan_and_require_a_fresh_review_after_rejection() {
        use serde_json::{json, to_value};
        let plan = UpdatePlan {
            changes: vec!["Upgrade demo".into(), "Vendor change demo".into()],
            affected: 1,
            download_bytes: None,
            reboot: false,
            restart: true,
            commands: vec!["first".into(), "second".into()],
        };
        let review = Phase::Review {
            plan: plan.clone(),
            changed: true,
        };
        for (action, value) in [
            (UpdateAction::Rpm, "rpm"),
            (UpdateAction::DistUpgrade, "distUpgrade"),
            (UpdateAction::Flatpak, "flatpak"),
            (UpdateAction::Snap, "snap"),
        ] {
            assert_eq!(
                to_value(PreviewArgs { action }).unwrap(),
                json!({"action": value})
            );
            let (command, args) = review.request(&update(action), "op").unwrap();
            assert_eq!(command, "apply_updates");
            assert_eq!(
                to_value(args).unwrap(),
                json!({"request": {
                    "operationId": "op", "action": value, "reviewedPlan": plan.clone()
                }})
            );
        }
        let (command, args) = review.request(&PendingDialog::Cleanup, "op").unwrap();
        assert_eq!(command, "cleanup_flatpak_unused");
        assert_eq!(
            to_value(args).unwrap(),
            json!({"request": {
                    "operationId": "op", "reviewedPlan": plan.clone()
            }})
        );
        for pending in [update(UpdateAction::DistUpgrade), PendingDialog::Cleanup] {
            let next = Phase::after_error(&pending, IpcError::new("review_required", "Changed"));
            assert!(matches!(next, Phase::Planning { changed: true }));
            assert!(next.request(&pending, "op").is_none());
        }
        assert!(matches!(
            Phase::after_error(
                &PendingDialog::Refresh,
                IpcError::new("review_required", "Changed")
            ),
            Phase::Failed { .. }
        ));
    }
}

#[derive(Clone, PartialEq)]
enum Phase {
    Idle,
    Planning {
        changed: bool,
    },
    Review {
        plan: UpdatePlan,
        changed: bool,
    },
    NoChanges(String),
    Running,
    Done(OperationResult),
    Failed {
        message: String,
        result: Option<OperationResult>,
    },
}

impl Phase {
    fn reviewed_plan(&self) -> Option<UpdatePlan> {
        let Self::Review { plan, .. } = self else {
            return None;
        };
        complete_plan(plan).then(|| plan.clone())
    }

    fn request(
        &self,
        pending: &PendingDialog,
        operation_id: &str,
    ) -> Option<(&'static str, RequestArgs<ReviewedRequest>)> {
        let plan = self.reviewed_plan()?;
        let (command, request) = match pending {
            PendingDialog::Update { action, .. } => (
                "apply_updates",
                ReviewedRequest::Update(UpdateRequest {
                    operation_id: operation_id.into(),
                    action: *action,
                    reviewed_plan: Some(plan),
                }),
            ),
            PendingDialog::Cleanup => (
                "cleanup_flatpak_unused",
                ReviewedRequest::Cleanup(CleanupRequest {
                    operation_id: operation_id.into(),
                    reviewed_plan: plan,
                }),
            ),
            _ => return None,
        };
        Some((command, RequestArgs { request }))
    }

    fn after_error(pending: &PendingDialog, error: IpcError) -> Self {
        if pending.needs_plan() && error.code == "review_required" {
            Self::Planning { changed: true }
        } else {
            Self::Failed {
                message: error.message,
                result: None,
            }
        }
    }
}

fn complete_plan(plan: &UpdatePlan) -> bool {
    // One package may have multiple entries, e.g. an upgrade and a vendor change.
    plan.affected > 0
        && plan.affected <= plan.changes.len()
        && !plan.commands.is_empty()
        && plan
            .changes
            .iter()
            .chain(&plan.commands)
            .all(|line| !line.trim().is_empty())
}

impl PendingDialog {
    fn needs_plan(&self) -> bool {
        matches!(self, Self::Update { .. } | Self::Cleanup)
    }

    pub(crate) fn scan_allows(&self, load: &Load<UpdatesPayload>) -> bool {
        let source = match self {
            Self::Update { action, .. } => action.source(),
            Self::Cleanup => PackageSource::Flatpak,
            _ => return true,
        };
        matches!(load, Load::Ready(scan)
            if !scan.incomplete_sources.contains(&source)
                && scan.sources.iter().any(|s| s.source == source && s.available))
    }
}

fn dialog_ref(dialog: &NodeRef<html::Dialog>) -> Option<web_sys::HtmlDialogElement> {
    dialog.get()
}

fn pending_title(pending: &PendingDialog) -> String {
    match pending {
        PendingDialog::Remove(app) => match app.source {
            PackageSource::Local => format!("Move {} to Trash?", app.display_name),
            _ => format!("Uninstall {}?", app.display_name),
        },
        PendingDialog::Update { action, .. } => match action {
            UpdateAction::Rpm => "Install RPM updates?".into(),
            UpdateAction::DistUpgrade => "Run a full distribution upgrade?".into(),
            UpdateAction::Flatpak => "Update Flatpaks?".into(),
            UpdateAction::Snap => "Refresh snaps?".into(),
        },
        PendingDialog::Cleanup => "Remove unused Flatpak runtimes?".into(),
        PendingDialog::Refresh => "Refresh repository metadata?".to_string(),
        PendingDialog::Rollback(snapshot) => format!("Roll back to snapshot #{}?", snapshot.id),
    }
}

fn icon_for(pending: &PendingDialog) -> &'static str {
    match pending {
        PendingDialog::Remove(_) => "trash",
        PendingDialog::Update { .. } => "download",
        PendingDialog::Cleanup => "trash",
        PendingDialog::Refresh => "refresh",
        PendingDialog::Rollback(_) => "history",
    }
}

fn confirm_label(pending: &PendingDialog) -> &'static str {
    match pending {
        PendingDialog::Remove(app) => match app.source {
            PackageSource::Local if app.launcher_missing => "Move launcher to Trash",
            PackageSource::Local => "Move to Trash",
            _ => "Uninstall",
        },
        PendingDialog::Update { action, .. } => match action {
            UpdateAction::Rpm => "Install RPM updates",
            UpdateAction::DistUpgrade => "Run full distribution upgrade",
            UpdateAction::Flatpak => "Update Flatpaks",
            UpdateAction::Snap => "Refresh snaps",
        },
        PendingDialog::Cleanup => "Remove unused runtimes",
        PendingDialog::Refresh => "Refresh repositories",
        PendingDialog::Rollback(_) => "Roll back",
    }
}

fn needs_admin(pending: &PendingDialog) -> bool {
    match pending {
        PendingDialog::Remove(app) => match app.source {
            PackageSource::Flatpak => app.installation.as_deref() != Some("user"),
            PackageSource::Local => false,
            PackageSource::Rpm | PackageSource::Snap => true,
        },
        PendingDialog::Update { .. } | PendingDialog::Cleanup => true,
        PendingDialog::Refresh => true,
        PendingDialog::Rollback(_) => true,
    }
}

fn command_preview(pending: &PendingDialog, remove_unused_deps: bool, delete_data: bool) -> String {
    match pending {
        PendingDialog::Remove(app) => match app.source {
            PackageSource::Rpm => {
                let target = stacer_plus_shared::rpm_target(&app.id).unwrap_or_default();
                format!(
                    "zypper {}",
                    stacer_plus_shared::rpm_remove_args(&target, remove_unused_deps).join(" ")
                )
            }
            PackageSource::Local => "gio trash (only the reviewed files)".to_string(),
            PackageSource::Flatpak => {
                let scope = app.installation.as_deref().unwrap_or("system");
                let mut command = if scope == "user" {
                    String::from("flatpak uninstall --noninteractive --user")
                } else {
                    String::from("pkexec flatpak uninstall --noninteractive --system")
                };
                if delete_data {
                    command.push_str(" --delete-data");
                }
                command.push(' ');
                command.push_str(app.id.splitn(3, ':').nth(2).unwrap_or(&app.name));
                command
            }
            PackageSource::Snap => format!("pkexec snap remove {}", app.name),
        },
        PendingDialog::Update { .. } | PendingDialog::Cleanup => String::new(),
        PendingDialog::Refresh => "pkexec zypper --non-interactive refresh".to_string(),
        PendingDialog::Rollback(snapshot) => format!("pkexec snapper rollback {}", snapshot.id),
    }
}

fn start_operation(
    state: AppState,
    phase: RwSignal<Phase>,
    logs: RwSignal<Vec<String>>,
    progress: RwSignal<Option<String>>,
    pending: PendingDialog,
    remove_unused_deps: bool,
    delete_data: bool,
    preview: RwSignal<Vec<String>>,
    review_id: StoredValue<Option<String>>,
) {
    let operation_id = review_id.get_value().unwrap_or_else(|| {
        format!(
            "op-{:x}-{:x}",
            now_ms() as u64,
            (js_sys::Math::random() * 1_000_000_000.0) as u64
        )
    });

    let (command, payload): (&'static str, JsValue) = match &pending {
        PendingDialog::Remove(app) => {
            let request = RemoveRequest {
                operation_id: operation_id.clone(),
                id: app.id.clone(),
                remove_unused_deps,
                delete_data,
                reviewed_changes: preview.get_untracked(),
            };
            let reviewable = matches!(app.source, PackageSource::Rpm | PackageSource::Local);
            if reviewable && request.reviewed_changes.is_empty() {
                review_id.set_value(Some(operation_id));
                phase.set(Phase::Running);
                logs.set(vec![if app.source == PackageSource::Local {
                    "Checking the verified files before moving them to Trash…".into()
                } else {
                    "Checking affected packages with Zypper (dry run only)…".into()
                }]);
                spawn_local(async move {
                    match bridge::call::<Vec<String>>(
                        "preview_removal",
                        bridge::args(&RequestArgs { request }),
                    )
                    .await
                    {
                        Ok(changes) if !changes.is_empty() => {
                            preview.set(changes);
                            phase.set(Phase::Idle);
                        }
                        result => {
                            let error = result.err().unwrap_or_else(|| {
                                stacer_plus_shared::IpcError::new(
                                    "missing_plan",
                                    "No removal plan was returned.",
                                )
                            });
                            logs.set(vec![error
                                .detail
                                .unwrap_or_else(|| "No packages were removed.".into())]);
                            phase.set(Phase::Failed {
                                message: error.message,
                                result: None,
                            });
                        }
                    }
                });
                return;
            }
            let args = bridge::args(&RequestArgs { request });
            ("remove_app", args)
        }
        PendingDialog::Update { .. } | PendingDialog::Cleanup => {
            if !state
                .updates
                .with_untracked(|scan| pending.scan_allows(scan))
            {
                return;
            }
            let Some((command, args)) =
                phase.with_untracked(|p| p.request(&pending, &operation_id))
            else {
                return;
            };
            (command, bridge::args(&args))
        }
        PendingDialog::Refresh => {
            let request = RefreshRequest {
                operation_id: operation_id.clone(),
            };
            let args = bridge::args(&RequestArgs { request });
            ("refresh_repositories", args)
        }
        PendingDialog::Rollback(snapshot) => {
            let request = SnapshotRequest {
                operation_id: operation_id.clone(),
                id: snapshot.id,
            };
            let args = bridge::args(&RequestArgs { request });
            ("rollback_snapshot", args)
        }
    };

    phase.set(Phase::Running);
    logs.set(Vec::new());
    progress.set(None);

    let stop = Rc::new(Cell::new(false));
    let poll_stop = stop.clone();
    let poll_id = operation_id.clone();
    spawn_local(async move {
        loop {
            TimeoutFuture::new(320).await;
            if poll_stop.get() {
                break;
            }
            if let Ok(log) = fetch_operation_log().await {
                if !poll_stop.get() && log.operation_id.as_deref() == Some(poll_id.as_str()) {
                    if progress.with_untracked(|current| *current != log.progress) {
                        progress.set(log.progress);
                    }
                    if logs.with_untracked(|current| *current != log.lines) {
                        logs.set(log.lines);
                    }
                }
            }
        }
    });

    let done_stop = stop.clone();
    spawn_local(async move {
        let result = bridge::call::<OperationResult>(command, payload).await;
        done_stop.set(true);
        preview.set(Vec::new());
        match result {
            Ok(result) => {
                logs.set(result.log.clone());
                if result.success {
                    phase.set(Phase::Done(result));
                } else {
                    let message = result.summary.clone();
                    phase.set(Phase::Failed {
                        message,
                        result: Some(result),
                    });
                }
                state.load_all(false);
            }
            Err(error) => {
                logs.set(vec![error
                    .detail
                    .clone()
                    .unwrap_or_else(|| error.message.clone())]);
                let next = Phase::after_error(&pending, error);
                if pending.needs_plan() && matches!(next, Phase::Failed { .. }) {
                    state.reload_updates();
                }
                phase.set(next);
            }
        }
    });
}

fn log_block(logs: RwSignal<Vec<String>>) -> AnyView {
    view! {
        <div class="dialog-log">
            {move || {
                let lines = logs.get();
                if lines.is_empty() {
                    view! { <p class="log-empty">"Waiting for output…"</p> }.into_any()
                } else {
                    view! { <pre class="log" tabindex="0">{lines.join("\n")}</pre> }.into_any()
                }
            }}
        </div>
    }
    .into_any()
}

#[component]
pub fn OperationDialog(state: AppState) -> impl IntoView {
    let dialog: NodeRef<html::Dialog> = NodeRef::new();
    let phase = RwSignal::new(Phase::Idle);
    let logs = RwSignal::new(Vec::<String>::new());
    let progress = RwSignal::new(None::<String>);
    let remove_unused_deps = RwSignal::new(false);
    let delete_data = RwSignal::new(false);
    let preview = RwSignal::new(Vec::<String>::new());
    let review_id = StoredValue::new(None::<String>);
    let was_open = StoredValue::new(false);

    Effect::new(move |_| {
        let pending = state.pending.get();
        let is_open = was_open.get_value();
        match pending {
            Some(pending) if !is_open => {
                phase.set(if pending.needs_plan() {
                    Phase::Planning { changed: false }
                } else {
                    Phase::Idle
                });
                logs.set(Vec::new());
                progress.set(None);
                remove_unused_deps.set(false);
                delete_data.set(false);
                preview.set(Vec::new());
                if let Some(el) = dialog_ref(&dialog) {
                    if !el.open() {
                        let _ = el.show_modal();
                    }
                }
                was_open.set_value(true);
            }
            None if is_open => {
                review_id.set_value(None);
                spawn_local(async move {
                    let _ = bridge::call_ok("cancel_review", bridge::empty_args()).await;
                });
                if let Some(el) = dialog_ref(&dialog) {
                    if el.open() {
                        el.close();
                    }
                }
                was_open.set_value(false);
                phase.set(Phase::Idle);
                logs.set(Vec::new());
            }
            _ => {}
        }
    });

    // Closing the dialog or leaving Planning discards any late preview response.
    Effect::new(move |_| {
        let Some(changed) = phase.with(|p| match p {
            Phase::Planning { changed } => Some(*changed),
            _ => None,
        }) else {
            return;
        };
        let Some(pending) = state.pending.get() else {
            return;
        };
        if !state
            .updates
            .with_untracked(|scan| pending.scan_allows(scan))
        {
            logs.set(vec!["Close this dialog and retry the update check.".into()]);
            phase.set(Phase::Failed {
                message: "This source needs a complete scan.".into(),
                result: None,
            });
            return;
        }
        let (command, args) = match pending {
            PendingDialog::Update { action, .. } => {
                ("preview_updates", bridge::args(&PreviewArgs { action }))
            }
            PendingDialog::Cleanup => ("preview_flatpak_unused", bridge::empty_args()),
            _ => return,
        };
        spawn_local_scoped_with_cancellation(async move {
            match bridge::call::<UpdatePlan>(command, args).await {
                Ok(plan) => phase.set(Phase::Review { plan, changed }),
                Err(error) if error.code == "no_updates" => {
                    phase.set(Phase::NoChanges(error.message))
                }
                Err(error) => {
                    logs.set(vec![error
                        .detail
                        .unwrap_or_else(|| "No changes were made.".into())]);
                    phase.set(Phase::Failed {
                        message: error.message,
                        result: None,
                    });
                }
            }
        });
    });

    let on_confirm = move |_| {
        if let Some(pending) = state.pending.get_untracked() {
            match phase.get_untracked() {
                Phase::Failed { .. } if pending.needs_plan() => {
                    phase.set(Phase::Planning { changed: false });
                    return;
                }
                Phase::Idle | Phase::Review { .. } | Phase::Failed { .. } => {}
                _ => return,
            }
            start_operation(
                state,
                phase,
                logs,
                progress,
                pending,
                remove_unused_deps.get_untracked(),
                delete_data.get_untracked(),
                preview,
                review_id,
            );
        }
    };

    view! {
        <dialog
            node_ref=dialog
            class="dialog"
            aria-labelledby="operation-dialog-title"
            on:cancel=move |ev: leptos::ev::Event| {
                if matches!(phase.get_untracked(), Phase::Running) {
                    ev.prevent_default();
                } else {
                    state.pending.set(None);
                }
            }
            on:close=move |_| {
                if !matches!(phase.get_untracked(), Phase::Running)
                    && state.pending.get_untracked().is_some()
                {
                    state.pending.set(None);
                }
            }
            on:click=move |ev| {
                let on_backdrop = ev
                    .target()
                    .and_then(|target| {
            use wasm_bindgen::JsCast;
            target.dyn_into::<web_sys::HtmlDialogElement>().ok()
        })
                    .is_some();
                if on_backdrop && !matches!(phase.get_untracked(), Phase::Running) {
                    state.pending.set(None);
                }
            }
        >
            <div class="dialog-card">
                {move || {
                    let Some(pending) = state.pending.get() else {
                        return view! { <span></span> }.into_any();
                    };
                    let current = phase.get();
                    match current {
                        Phase::Planning { changed } => planning_view(state, &pending, changed),
                        Phase::NoChanges(message) => view! {
                            <header class="dialog-head">
                                <span class="dialog-icon dialog-icon--ok"><Icon name="check" size=22 /></span>
                                <h2 id="operation-dialog-title">"No changes needed"</h2>
                            </header>
                            <div class="dialog-body"><p class="dialog-lead" role="status">{message}</p></div>
                            <footer class="dialog-foot">
                                <button type="button" class="btn btn--primary" autofocus=true on:click=move |_| state.pending.set(None)>"Close"</button>
                            </footer>
                        }.into_any(),
                        Phase::Review { plan, changed } => review_view(
                            state,
                            &pending,
                            plan,
                            changed,
                            on_confirm,
                        ),
                        Phase::Idle => idle_view(
                            state,
                            remove_unused_deps,
                            delete_data,
                            preview,
                            pending,
                            on_confirm,
                        )
                        .into_any(),
                        Phase::Running => running_view(&pending, logs, progress).into_any(),
                        Phase::Done(result) => {
                            done_view(state, dialog, &result, logs).into_any()
                        }
                        Phase::Failed { message, result } => {
                            failed_view(state, logs, pending, message, result, on_confirm)
                                .into_any()
                        }
                    }
                }}
            </div>
        </dialog>
    }
}

fn idle_view(
    state: AppState,
    remove_unused_deps: RwSignal<bool>,
    delete_data: RwSignal<bool>,
    preview: RwSignal<Vec<String>>,
    pending: PendingDialog,
    on_confirm: impl Fn(leptos::ev::MouseEvent) + Copy + 'static,
) -> AnyView {
    let title = pending_title(&pending);
    let icon = icon_for(&pending);
    let label = confirm_label(&pending);
    let is_remove = matches!(pending, PendingDialog::Remove(_));
    let rpm_remove =
        matches!(&pending, PendingDialog::Remove(app) if app.source == PackageSource::Rpm);
    let local_remove =
        matches!(&pending, PendingDialog::Remove(app) if app.source == PackageSource::Local);
    let checking = move || (rpm_remove || local_remove) && preview.with(Vec::is_empty);
    let admin = needs_admin(&pending);

    let description = match &pending {
        PendingDialog::Remove(app) => match app.source {
            PackageSource::Local => "Only the verified application files and launcher are moved to Trash. Profiles, settings, projects and personal files stay in place.".into(),
            _ => format!(
                "{} · {} · {}. Reinstallation depends on the original package or a matching repository.",
                crate::format::source_full_label(app.source,app.installation.as_deref()),app.name,app.version
            ),
        },
        PendingDialog::Update { .. } | PendingDialog::Cleanup => return planning_view(state, &pending, false),
        PendingDialog::Refresh => {
            "Stacer Plus runs zypper refresh so the next update check sees the newest repository metadata. Installed packages are not changed.".to_string()
        }
        PendingDialog::Rollback(snapshot) => format!(
            "Stacer Plus runs snapper rollback {} on the root configuration. The current system state is saved as a snapshot and the next boot starts from snapshot #{}. Reboot to apply the change.",
            snapshot.id, snapshot.id
        ),
    };

    let options = match &pending {
        PendingDialog::Remove(app) => match app.source {
            PackageSource::Rpm => view! {
                <label class="check">
                    <input
                        type="checkbox"
                        prop:checked=move || remove_unused_deps.get()
                        on:change=move |ev| {
                            preview.set(Vec::new());
                            remove_unused_deps.set(event_target_checked(&ev));
                        }
                    />
                    <span class="check-body">
                        <span class="check-title">"Also remove unused dependencies"</span>
                        <span class="check-help">"Adds --clean-deps so libraries nothing else needs are removed too."</span>
                    </span>
                </label>
            }
            .into_any(),
            PackageSource::Flatpak => view! {
                <label class="check">
                    <input
                        type="checkbox"
                        prop:checked=move || delete_data.get()
                        on:change=move |ev| delete_data.set(event_target_checked(&ev))
                    />
                    <span class="check-body">
                        <span class="check-title">"Delete app data"</span>
                        <span class="check-help">"Also deletes this app's settings and saved data. This cannot be undone."</span>
                    </span>
                </label>
            }
            .into_any(),
            PackageSource::Local | PackageSource::Snap => view! { <span></span> }.into_any(),
        },
        _ => view! { <span></span> }.into_any(),
    };

    view! {
        <header class="dialog-head">
            <span class="dialog-icon dialog-icon--danger-soft"><Icon name=icon size=22 /></span>
            <h2 id="operation-dialog-title">{title}</h2>
        </header>
        <div class="dialog-body">
            <p class="dialog-lead">{description}</p>
            {options}
            {move || (rpm_remove || local_remove).then(|| if checking() {
                view!{<p class="dialog-note" role="status">{if local_remove { "Review the verified files first. Nothing moves to Trash until you confirm." } else { "Review the affected packages first. Nothing is removed until you confirm." }}</p>}.into_any()
            } else {
                let changes = preview.get();
                view! {<section aria-live="polite"><strong>{format!("Review affected packages ({})",changes.len())}</strong>
                    <ul class="removal-changes" tabindex="0">{changes.into_iter().map(|c| view!{<li>{c}</li>}).collect::<Vec<_>>()}</ul>
                    <p class="dialog-note">{if local_remove { "Confirm within 3 minutes. Files are rechecked before they move to Trash." } else { "Confirm within 3 minutes. If the plan changes, removal will stop." }}</p>
                </section>}.into_any()
            })}
            <div class="command-block">
                <span class="field-label">{if rpm_remove || local_remove {"Action after review"} else {"Package manager command"}}</span>
                <pre class="command-preview"><code>{move || command_preview(&pending, remove_unused_deps.get(), delete_data.get())}</code></pre>
            </div>
            {if admin {
                view! {
                    <p class="dialog-note">
                        <Icon name="lock" size=18 />
                        <span>{if rpm_remove {"One system approval covers the preview and this removal."} else {"This action may require administrator approval."}}</span>
                    </p>
                }.into_any()
            } else {
                view! {
                    <p class="dialog-note">
                        <Icon name="info" size=18 />
                        <span>"This runs as your user account. No administrator password is needed."</span>
                    </p>
                }.into_any()
            }}
        </div>
        <footer class="dialog-foot">
            <button type="button" class="btn btn--ghost" autofocus=true on:click=move |_| state.pending.set(None)>
                "Cancel"
            </button>
            <button
                type="button"
                class=move || if is_remove && !checking() { "btn btn--danger" } else { "btn btn--primary" }
                on:click=move |ev| on_confirm(ev)
            >
                {move || view! { <Icon name=if checking() {"search"} else {icon} size=18 /> }}
                {move || if checking() {if local_remove {"Check files to move"} else {"Check affected packages"} } else {label}}
            </button>
        </footer>
    }
    .into_any()
}

fn planning_view(state: AppState, pending: &PendingDialog, changed: bool) -> AnyView {
    let title = pending_title(pending);
    let message = if changed {
        "The plan changed or expired. Review the new plan before continuing."
    } else {
        "Checking proposed changes. Nothing will be applied until you review and confirm the plan."
    };
    view! {
        <header class="dialog-head dialog-head--plain">
            <Spinner class="spinner--lg" />
            <h2 id="operation-dialog-title">{title}</h2>
        </header>
        <div class="dialog-body">
            <p class="dialog-lead" role="status">{message}</p>
        </div>
        <footer class="dialog-foot">
            <button type="button" class="btn btn--ghost" autofocus=true on:click=move |_| state.pending.set(None)>"Cancel"</button>
        </footer>
    }
    .into_any()
}

fn review_view(
    state: AppState,
    pending: &PendingDialog,
    plan: UpdatePlan,
    changed: bool,
    on_confirm: impl Fn(leptos::ev::MouseEvent) + Copy + 'static,
) -> AnyView {
    let title = pending_title(pending);
    let label = confirm_label(pending);
    let cleanup = matches!(pending, PendingDialog::Cleanup);
    let allowed = state.updates.with(|scan| pending.scan_allows(scan));
    let complete = complete_plan(&plan);
    let commands = plan.commands.join("\n");
    let scope = match pending {
        PendingDialog::Update { action, visible, listed } => {
            let source = action.source().label();
            let noun = if *listed == 1 { "update" } else { "updates" };
            let scope = if *action == UpdateAction::DistUpgrade {
                "A full distribution upgrade (zypper dup) can remove or downgrade packages and change vendors."
            } else {
                "The plan covers the entire source, including any updates hidden by filters."
            };
            format!("Showing {visible} of {listed} listed {source} {noun}. {scope}")
        }
        PendingDialog::Cleanup => "Only the unused runtimes listed below will be removed from their user or system installations.".into(),
        _ => return ().into_any(),
    };
    let affected = if cleanup {
        crate::format::pluralize(plan.affected, "unused runtime", "unused runtimes")
    } else {
        crate::format::pluralize(plan.affected, "affected package", "affected packages")
    };
    let download = plan
        .download_bytes
        .map(crate::format::download_mb)
        .unwrap_or_else(|| "unknown".into());
    view! {
        <header class="dialog-head">
            <span class="dialog-icon" class:dialog-icon--danger-soft=cleanup><Icon name=icon_for(pending) size=22 /></span>
            <h2 id="operation-dialog-title">{title}</h2>
        </header>
        <div class="dialog-body">
            {changed.then(|| view! {
                <p class="dialog-note" role="alert"><Icon name="alert" size=18 />
                    <strong>"The previous plan changed or expired. Review this plan and confirm again."</strong>
                </p>
            })}
            <p class="dialog-lead">{scope}</p>
            {(!allowed || !complete).then(|| view! {
                <p class="inline-error" role="alert">{if !allowed {
                    "This source needs a complete scan. Close the preview and retry the update check."
                } else {
                    "The package manager returned an incomplete plan. Cancel and request a new preview."
                }}</p>
            })}
            {(!cleanup).then(|| view! {
                <div class="dialog-hint">
                    <p>"Planned download: "<strong>{download}</strong></p>
                    <p>"Package manager restart: "<strong>{if plan.restart { "Required" } else { "Not expected" }}</strong></p>
                    <p>"System reboot: "<strong>{if plan.reboot { "Required" } else { "Not expected" }}</strong></p>
                </div>
            })}
            <section aria-label="Planned changes">
                <strong>{format!("Planned changes: {affected}")}</strong>
                <ul class="removal-changes" tabindex="0">
                    {plan.changes.into_iter().map(|change| view! { <li>{change}</li> }).collect::<Vec<_>>()}
                </ul>
            </section>
            <div class="command-block">
                <span class="field-label">"Commands that will run"</span>
                <pre class="command-preview" tabindex="0"><code>{commands}</code></pre>
            </div>
        </div>
        <footer class="dialog-foot">
            <button type="button" class="btn btn--ghost" autofocus=true on:click=move |_| state.pending.set(None)>
                "Cancel"
            </button>
            <button type="button" class=if cleanup { "btn btn--danger" } else { "btn btn--primary" }
                disabled=!allowed || !complete on:click=on_confirm>
                <Icon name=icon_for(pending) size=18 />
                {label}
            </button>
        </footer>
    }
    .into_any()
}

fn running_view(
    pending: &PendingDialog,
    logs: RwSignal<Vec<String>>,
    progress: RwSignal<Option<String>>,
) -> AnyView {
    let title = pending_title(pending);
    view! {
        <header class="dialog-head dialog-head--plain">
            <Spinner class="spinner--lg" />
            <h2 id="operation-dialog-title">{title}</h2>
        </header>
        <div class="dialog-body">
            <p class="dialog-lead" role="status">{move || progress.get().unwrap_or_else(|| "Running the command…".into())}</p>
            <p class="dialog-hint">"Keep Stacer Plus open until it finishes."</p>
            {log_block(logs)}
        </div>
        <footer class="dialog-foot">
            <span class="dialog-progress-note"><Spinner /> "Working…"</span>
        </footer>
    }
    .into_any()
}

fn done_view(
    state: AppState,
    dialog: NodeRef<html::Dialog>,
    result: &OperationResult,
    logs: RwSignal<Vec<String>>,
) -> AnyView {
    let title = result.title.clone();
    let summary = result.summary.clone();
    let duration = crate::format::format_duration_ms(result.duration_ms);
    view! {
        <header class="dialog-head dialog-head--plain">
            <span class="dialog-icon dialog-icon--ok"><Icon name="check" size=22 /></span>
            <h2 id="operation-dialog-title">{title}</h2>
        </header>
        <div class="dialog-body">
            <p class="dialog-lead">{summary}</p>
            <p class="dialog-hint">"Finished in " {duration} " · recorded in Activity."</p>
            {log_block(logs)}
        </div>
        <footer class="dialog-foot">
            <button type="button" class="btn btn--primary" autofocus=true on:click=move |_| {
                if let Some(el) = dialog_ref(&dialog) {
                    el.close();
                } else {
                    state.pending.set(None);
                }
            }>
                "Close"
            </button>
        </footer>
    }
    .into_any()
}

fn failed_view(
    state: AppState,
    logs: RwSignal<Vec<String>>,
    pending: PendingDialog,
    message: String,
    result: Option<OperationResult>,
    on_confirm: impl Fn(leptos::ev::MouseEvent) + Copy + 'static,
) -> AnyView {
    let title = result
        .as_ref()
        .map(|result| result.title.clone())
        .unwrap_or_else(|| pending_title(&pending));
    view! {
        <header class="dialog-head dialog-head--plain">
            <span class="dialog-icon dialog-icon--error"><Icon name="alert" size=22 /></span>
            <h2 id="operation-dialog-title">{title}</h2>
        </header>
        <div class="dialog-body">
            <p class="dialog-lead">{message}</p>
            {log_block(logs)}
        </div>
        <footer class="dialog-foot">
            <button type="button" class="btn btn--ghost" autofocus=true on:click=move |_| state.pending.set(None)>
                "Close"
            </button>
            <button type="button" class="btn btn--primary" on:click=move |ev| on_confirm(ev)>
                <Icon name="refresh" size=18 />
                "Try again"
            </button>
        </footer>
    }
    .into_any()
}

#[component]
pub fn HelpDialog(state: AppState) -> impl IntoView {
    let dialog: NodeRef<html::Dialog> = NodeRef::new();
    let was_open = StoredValue::new(false);

    Effect::new(move |_| {
        let help = state.help.get();
        let is_open = was_open.get_value();
        match help {
            Some(_) if !is_open => {
                if let Some(el) = dialog_ref(&dialog) {
                    if !el.open() {
                        let _ = el.show_modal();
                    }
                }
                was_open.set_value(true);
            }
            None if is_open => {
                if let Some(el) = dialog_ref(&dialog) {
                    if el.open() {
                        el.close();
                    }
                }
                was_open.set_value(false);
            }
            _ => {}
        }
    });

    const SHORTCUTS: [(&str, &str, &str); 14] = [
        (
            "Ctrl+R",
            "Refresh",
            "Reload system details, packages and updates",
        ),
        ("Alt+1", "Dashboard", "Open the system pulse"),
        (
            "Alt+2",
            "System Cleaner",
            "Find and remove reclaimable files",
        ),
        (
            "Alt+3",
            "Startup Apps",
            "Manage programs that launch at login",
        ),
        ("Alt+4", "Services", "Start, stop and enable systemd units"),
        ("Alt+5", "Processes", "See and end running processes"),
        (
            "Alt+6",
            "Resources",
            "Watch live CPU, memory, disk and network use",
        ),
        (
            "Alt+7",
            "Installed software",
            "Browse and search installed packages",
        ),
        ("Alt+8", "Updates", "See pending package updates"),
        (
            "Alt+9",
            "Activity",
            "Review recent package and snapshot operations",
        ),
        (
            "/",
            "Search",
            "Jump to the search box on Installed software",
        ),
        ("Ctrl+/ or ?", "Shortcuts", "Show this list"),
        ("F1", "About", "About Stacer Plus"),
        ("Ctrl+Q", "Quit", "Close Stacer Plus"),
    ];

    view! {
        <dialog
            node_ref=dialog
            class="dialog dialog--help"
            aria-labelledby="help-dialog-title"
            on:cancel=move |_: leptos::ev::Event| state.help.set(None)
            on:close=move |_| {
                if state.help.get_untracked().is_some() {
                    state.help.set(None);
                }
            }
            on:click=move |ev| {
                let on_backdrop = ev
                    .target()
                    .and_then(|target| {
            use wasm_bindgen::JsCast;
            target.dyn_into::<web_sys::HtmlDialogElement>().ok()
        })
                    .is_some();
                if on_backdrop {
                    state.help.set(None);
                }
            }
        >
            <div class="dialog-card">
                {move || match state.help.get() {
                    Some(HelpKind::About) => view! {
                        <header class="dialog-head dialog-head--plain">
                            <span class="dialog-icon dialog-icon--brand"><Logo class="logo logo--sm" /></span>
                            <h2 id="help-dialog-title">"About Stacer Plus"</h2>
                        </header>
                        <div class="dialog-body about-body">
                            <p class="about-name">"Stacer Plus"</p>
                            <p class="about-version">"Version " {env!("CARGO_PKG_VERSION")} " · openSUSE system optimizer"</p>
                            <p class="dialog-lead">
                                "A calm system optimizer, cleaner and app manager for openSUSE Tumbleweed with GNOME. Watch live resources, clean caches and logs, manage startup apps, services and processes, and review installed packages and updates in one place."
                            </p>
                            <ul class="about-list">
                                <li><Icon name="shield-check" size=18 /><span>"Runs entirely on this computer with Rust, Tauri 2 and Leptos. No remote content, no shell plugin."</span></li>
                                <li><Icon name="lock" size=18 /><span>"Review package commands before confirming. RPM removals include a dependency check."</span></li>
                                <li><Icon name="package" size=18 /><span>"Works with zypper (RPM), Flatpak and Snap. Protected system packages cannot be removed."</span></li>
                            </ul>
                        </div>
                        <footer class="dialog-foot">
                            <button type="button" class="btn btn--primary" autofocus=true on:click=move |_| state.help.set(None)>
                                "Close"
                            </button>
                        </footer>
                    }.into_any(),
                    Some(HelpKind::Shortcuts) | None => view! {
                        <header class="dialog-head dialog-head--plain">
                            <span class="dialog-icon dialog-icon--neutral"><Icon name="keyboard" size=22 /></span>
                            <h2 id="help-dialog-title">"Keyboard shortcuts"</h2>
                            <button type="button" class="icon-btn dialog-x" aria-label="Close shortcuts" on:click=move |_| state.help.set(None)>
                                <Icon name="x" size=20 />
                            </button>
                        </header>
                        <div class="dialog-body">
                            <dl class="shortcut-list">
                                {SHORTCUTS.iter().map(|(keys, name, detail)| view! {
                                    <div class="shortcut-row">
                                        <dt><kbd>{*keys}</kbd></dt>
                                        <dd>
                                            <span class="shortcut-name">{*name}</span>
                                            <span class="shortcut-detail">{*detail}</span>
                                        </dd>
                                    </div>
                                }).collect::<Vec<_>>()}
                            </dl>
                        </div>
                        <footer class="dialog-foot">
                            <button type="button" class="btn btn--primary" autofocus=true on:click=move |_| state.help.set(None)>
                                "Close"
                            </button>
                        </footer>
                    }.into_any(),
                }}
            </div>
        </dialog>
    }
}

#[component]
pub fn ClearActivityDialog(state: AppState) -> impl IntoView {
    let dialog: NodeRef<html::Dialog> = NodeRef::new();
    let busy = RwSignal::new(false);
    let error = RwSignal::new(Option::<String>::None);
    let was_open = StoredValue::new(false);

    Effect::new(move |_| {
        let confirm = state.clear_activity_confirm.get();
        let is_open = was_open.get_value();
        match confirm {
            true if !is_open => {
                error.set(None);
                busy.set(false);
                if let Some(el) = dialog_ref(&dialog) {
                    if !el.open() {
                        let _ = el.show_modal();
                    }
                }
                was_open.set_value(true);
            }
            false if is_open => {
                if let Some(el) = dialog_ref(&dialog) {
                    if el.open() {
                        el.close();
                    }
                }
                was_open.set_value(false);
                error.set(None);
            }
            _ => {}
        }
    });

    let confirm = move |_| {
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            match bridge::call::<serde_json::Value>("clear_activity", bridge::empty_args()).await {
                Ok(_) => {
                    busy.set(false);
                    state.activity.set(Load::Ready(Vec::new()));
                    state.clear_activity_confirm.set(false);
                    state.toast("Activity history cleared.", ToastTone::Success);
                }
                Err(failure) => {
                    busy.set(false);
                    error.set(Some(failure.message));
                }
            }
        });
    };

    view! {
        <dialog
            node_ref=dialog
            class="dialog dialog--sm"
            aria-labelledby="clear-dialog-title"
            on:cancel=move |ev: leptos::ev::Event| {
                if busy.get_untracked() {
                    ev.prevent_default();
                } else {
                    state.clear_activity_confirm.set(false);
                }
            }
            on:close=move |_| {
                if !busy.get_untracked() && state.clear_activity_confirm.get_untracked() {
                    state.clear_activity_confirm.set(false);
                }
            }
            on:click=move |ev| {
                let on_backdrop = ev
                    .target()
                    .and_then(|target| {
            use wasm_bindgen::JsCast;
            target.dyn_into::<web_sys::HtmlDialogElement>().ok()
        })
                    .is_some();
                if on_backdrop && !busy.get_untracked() {
                    state.clear_activity_confirm.set(false);
                }
            }
        >
            <div class="dialog-card">
                <header class="dialog-head dialog-head--plain">
                    <span class="dialog-icon dialog-icon--danger-soft"><Icon name="history" size=22 /></span>
                    <h2 id="clear-dialog-title">"Clear activity history?"</h2>
                </header>
                <div class="dialog-body">
                    <p class="dialog-lead">
                        "This deletes Stacer Plus's local record of past uninstalls, updates and refreshes. Installed software is not affected."
                    </p>
                    {move || error.get().map(|message| view! {
                        <p class="inline-error" role="alert"><Icon name="alert" size=18 /><span>{message}</span></p>
                    })}
                </div>
                <footer class="dialog-foot">
                    <button type="button" class="btn btn--ghost" autofocus=true disabled=move || busy.get() on:click=move |_| state.clear_activity_confirm.set(false)>
                        "Cancel"
                    </button>
                    <button type="button" class="btn btn--danger" disabled=move || busy.get() on:click=confirm>
                        {move || if busy.get() { view! { <Spinner /> "Clearing…" }.into_any() } else { view! { <Icon name="trash" size=18 /> "Clear history" }.into_any() }}
                    </button>
                </footer>
            </div>
        </dialog>
    }
}
