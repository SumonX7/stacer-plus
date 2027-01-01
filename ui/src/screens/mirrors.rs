use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;
use stacer_plus_shared::mirrors::{Mirror, MirrorChange, MirrorReport};

use crate::bridge;
use crate::components::Spinner;
use crate::format::{format_bytes, format_uptime};
use crate::state::{AppState, Load, ToastTone};

#[derive(serde::Serialize)]
struct ChangeArgs {
    request: MirrorChange,
}

#[derive(Clone)]
enum Phase {
    Idle,
    Checking,
    Results(MirrorReport),
    Saving,
    Saved(String),
    Failed(String),
}

fn choice(report: &MirrorReport, target: &str) -> Option<MirrorChange> {
    let settings = report.settings.as_ref().ok()?;
    if target == settings.current
        || settings
            .previous
            .as_deref()
            .is_some_and(|url| url != target)
        || !report
            .packman
            .iter()
            .any(|m| m.url == target && m.result.is_ok())
    {
        return None;
    }
    Some(MirrorChange {
        review: report.review,
        current: settings.current.clone(),
        target: target.to_owned(),
        restore: settings.previous.is_some(),
    })
}

fn host(url: &str) -> &str {
    url.strip_prefix("https://")
        .and_then(|s| s.split('/').next())
        .unwrap_or(url)
}

fn result_row(
    row: &Mirror,
    first: bool,
    report: Option<&MirrorReport>,
    selected: RwSignal<Option<MirrorChange>>,
    blocked: Signal<bool>,
) -> impl IntoView {
    let name = host(&row.url).to_owned();
    let settings = report.and_then(|r| r.settings.as_ref().ok());
    let current = settings.is_some_and(|s| s.current == row.url);
    let saved = settings.is_some_and(|s| s.previous.as_ref() == Some(&row.url));
    let action = report.and_then(|r| choice(r, &row.url)).map(|request| {
        let label = if request.restore {
            "Review restore"
        } else {
            "Review change"
        };
        view! {
            <button type="button" class="btn btn--secondary btn--sm" disabled=move || blocked.get()
                aria-label=format!("{label} to {name}")
                on:click=move |_| selected.set(Some(request.clone()))>{label}</button>
        }
    });
    let detail = match &row.result {
        Ok(speed) => {
            let age = if speed.metadata_seconds < 60 {
                "under 1 min".into()
            } else {
                format_uptime(speed.metadata_seconds)
            };
            format!(
                "{}/s · {} ms to first byte · Metadata age: {age}",
                format_bytes(speed.bytes_per_second),
                speed.latency_ms
            )
        }
        Err(error) => format!("Unavailable: {error}"),
    };
    view! {
        <li class="source-item">
            <div class="source-body">
                <div class="snapshot-head-line">
                    <span class="source-name" title=row.url.clone()>{name}</span>
                    {current.then(|| view! { <span class="badge badge--muted">"Current"</span> })}
                    {saved.then(|| view! { <span class="badge badge--muted">"Saved"</span> })}
                    {(first && row.result.is_ok()).then(|| view! { <span class="badge badge--ok">"Fastest"</span> })}
                </div>
                <span class="source-detail">{detail}</span>
            </div>
            {action}
        </li>
    }
}

fn results(
    report: MirrorReport,
    selected: RwSignal<Option<MirrorChange>>,
    blocked: Signal<bool>,
) -> impl IntoView {
    let packman_note = match &report.settings {
        Err(reason) => format!("Skipped. {reason}"),
        Ok(s) if s.previous.is_some() => "Restore the saved mirror before choosing another. Only mirrors that passed this check are available.".into(),
        Ok(_) => "Review a mirror to change the Packman URL. Your current setting will be saved.".into(),
    };
    let oss_note = if report.oss_enabled {
        "The openSUSE service manages download.opensuse.org. These results are read-only."
    } else {
        "Skipped. No supported, enabled Slowroll OSS service was found."
    };
    let packman = report
        .packman
        .iter()
        .enumerate()
        .map(|(i, m)| result_row(m, i == 0, Some(&report), selected, blocked))
        .collect_view();
    let oss = report
        .oss
        .iter()
        .enumerate()
        .map(|(i, m)| result_row(m, i == 0, None, selected, blocked))
        .collect_view();
    view! {
        <section aria-labelledby="mirror-packman">
            <header class="panel-head"><div>
                <h3 id="mirror-packman">"Packman for Slowroll"</h3>
                <p class="panel-sub">{packman_note}</p>
            </div></header>
            <ul class="source-list">{packman}</ul>
        </section>
        <section aria-labelledby="mirror-oss">
            <header class="panel-head"><div>
                <h3 id="mirror-oss">"Slowroll OSS"</h3>
                <p class="panel-sub">{oss_note}</p>
            </div></header>
            <ul class="source-list">{oss}</ul>
        </section>
    }
}

#[component]
pub fn Mirrors(state: AppState) -> impl IntoView {
    let phase = RwSignal::new(Phase::Idle);
    let selected = RwSignal::new(None::<MirrorChange>);
    let dialog = NodeRef::<html::Dialog>::new();
    let blocked = Signal::derive(move || {
        state.pending.with(Option::is_some)
            || state.refreshing.get()
            || state.updates.with(|load| matches!(load, Load::Loading))
            || phase.with(|p| matches!(p, Phase::Checking | Phase::Saving))
    });
    Effect::new(move |_| {
        let Some(el) = dialog.get() else {
            return;
        };
        if selected.with(Option::is_some) {
            if !el.open() && el.show_modal().is_err() {
                selected.set(None);
                phase.set(Phase::Failed(
                    "Could not open the confirmation. Check mirrors again.".into(),
                ));
            }
        } else if el.open() {
            el.close();
        }
    });
    let check = move |_| {
        if blocked.get_untracked() {
            return;
        }
        selected.set(None);
        phase.set(Phase::Checking);
        spawn_local(async move {
            let result = bridge::call::<MirrorReport>("list_mirrors", bridge::empty_args()).await;
            phase.try_set(match result {
                Ok(report) => Phase::Results(report),
                Err(error) => Phase::Failed(error.message),
            });
        });
    };
    let confirm = move |_| {
        if blocked.get_untracked() {
            return;
        }
        let Some(request) = selected.get_untracked() else {
            return;
        };
        selected.set(None);
        phase.set(Phase::Saving);
        spawn_local(async move {
            let target = host(&request.target).to_owned();
            let restore = request.restore;
            let result =
                bridge::call_ok("change_mirror", bridge::args(&ChangeArgs { request })).await;
            match result {
                Ok(()) => {
                    let message = if restore {
                        format!("Restored Packman to {target}.")
                    } else {
                        format!("Packman now uses {target}. Check mirrors again to restore the previous setting.")
                    };
                    state.toast(&message, ToastTone::Success);
                    phase.try_set(Phase::Saved(message));
                }
                Err(error) => {
                    if phase
                        .try_set(Phase::Failed(error.message.clone()))
                        .is_some()
                    {
                        state.toast(error.message, ToastTone::Error);
                    }
                }
            }
        });
    };
    view! {
        <section class="panel" aria-labelledby="mirrors-title">
            <header class="panel-head">
                <div>
                    <h2 id="mirrors-title">"Repository mirrors"</h2>
                    <p class="panel-sub" role="status">{move || phase.with(|p| match p {
                        Phase::Idle => "Compare trusted Slowroll mirrors using 256 KiB samples. Your settings stay unchanged.",
                        Phase::Checking => "Checking repository metadata and measuring download speeds…",
                        Phase::Results(_) => "Results are sorted by sample speed. Packman changes require a check within five minutes.",
                        Phase::Saving => "Waiting for administrator approval and verifying Packman settings…",
                        Phase::Saved(_) => "Refresh metadata to fetch package lists from the selected mirror.",
                        Phase::Failed(_) => "Check mirrors again before choosing a mirror.",
                    })}</p>
                </div>
                <button type="button" class="btn btn--secondary" disabled=move || blocked.get() on:click=check>
                    {move || phase.with(|p| matches!(p, Phase::Checking | Phase::Saving)).then(|| view! { <Spinner /> })}
                    {move || phase.with(|p| match p {
                        Phase::Idle => "Find fastest mirror",
                        Phase::Checking => "Checking mirrors…",
                        Phase::Saving => "Saving…",
                        Phase::Failed(_) => "Retry mirror check",
                        _ => "Check mirrors again",
                    })}
                </button>
            </header>
            {move || match phase.get() {
                Phase::Results(report) => results(report, selected, blocked).into_any(),
                Phase::Failed(message) => view! { <p class="warnings" role="alert">{message}</p> }.into_any(),
                Phase::Saved(message) => view! { <p class="panel-foot" role="status">{message}</p> }.into_any(),
                _ => ().into_any(),
            }}
        </section>
        <dialog node_ref=dialog class="dialog" aria-labelledby="mirror-confirm-title"
            on:cancel=move |_: leptos::ev::Event| selected.set(None)>
            {move || selected.get().map(|request| {
                let (title, note, label) = if request.restore {
                    ("Restore the saved Packman mirror?", "Restoring the original URL removes the saved copy.", "Restore mirror")
                } else {
                    ("Change the Packman mirror?", "Stacer Plus will save the current setting so you can restore it later.", "Change mirror")
                };
                view! {
                    <div class="dialog-card">
                        <header class="dialog-head"><h2 id="mirror-confirm-title">{title}</h2></header>
                        <div class="dialog-body">
                            <p class="dialog-lead"><strong>"Current URL"</strong><br />{request.current}</p>
                            <p class="dialog-lead"><strong>"New URL"</strong><br />{request.target}</p>
                            <p class="dialog-lead">{note}</p>
                            <p class="dialog-hint">"Administrator approval is required. Signing settings and the openSUSE service stay unchanged."</p>
                        </div>
                        <footer class="dialog-foot">
                            <button type="button" class="btn btn--secondary" on:click=move |_| selected.set(None)>"Cancel"</button>
                            <button type="button" class="btn btn--primary" disabled=move || blocked.get() on:click=confirm>{label}</button>
                        </footer>
                    </div>
                }
            })}
        </dialog>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stacer_plus_shared::mirrors::{PackmanSettings, Speed};

    #[test]
    fn only_successful_packman_alternatives_can_be_reviewed() {
        let row = |url: &str| Mirror {
            url: url.into(),
            result: Ok(Speed {
                latency_ms: 45,
                bytes_per_second: 1234,
                metadata_seconds: 60,
            }),
        };
        let mut report = MirrorReport {
            review: 13,
            oss_enabled: true,
            settings: Ok(PackmanSettings {
                current: "a".into(),
                previous: None,
            }),
            oss: vec![row("oss")],
            packman: vec![
                row("a"),
                row("b"),
                row("c"),
                Mirror {
                    url: "failed".into(),
                    result: Err("timeout".into()),
                },
            ],
        };
        for url in ["a", "oss", "failed", "absent"] {
            assert!(choice(&report, url).is_none());
        }
        let apply = choice(&report, "b").unwrap();
        assert_eq!(
            (
                apply.review,
                apply.current.as_str(),
                apply.target.as_str(),
                apply.restore
            ),
            (13, "a", "b", false)
        );
        report.settings.as_mut().unwrap().previous = Some("c".into());
        assert!(choice(&report, "b").is_none());
        assert!(choice(&report, "c").unwrap().restore);
        report.packman[2].result = Err("stale".into());
        assert!(choice(&report, "c").is_none());
        report.settings = Err("service managed".into());
        assert!(choice(&report, "b").is_none());
    }
}
