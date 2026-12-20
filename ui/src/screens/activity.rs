use leptos::prelude::*;
use stacer_plus_shared::ActivityEntry;

use crate::components::{badge_class, EmptyState, ErrorPanel, PageHead, SkeletonRows};
use crate::format::{
    action_label, format_duration_ms, format_timestamp, pluralize, relative_time, source_label,
};
use crate::icons::Icon;
use crate::state::{AppState, Load, Route};

#[component]
pub fn ActivityScreen(state: AppState) -> impl IntoView {
    let has_entries = move || match state.activity.get() {
        Load::Ready(entries) => !entries.is_empty(),
        _ => false,
    };

    view! {
        <div class="screen">
            <PageHead
                title="Activity"
                subtitle="Every change Stacer Plus ran, newest first, with its full output."
            >
                <button
                    type="button"
                    class="btn btn--ghost"
                    disabled=move || !has_entries()
                    on:click=move |_| state.clear_activity_confirm.set(true)
                >
                    <Icon name="trash" size=18 />
                    "Clear history"
                </button>
            </PageHead>

            {move || match state.activity.get() {
                Load::Loading => view! {
                    <div class="panel list-panel">
                        <SkeletonRows rows=4 />
                    </div>
                }
                .into_any(),
                Load::Failed(error) => view! {
                    <ErrorPanel
                        title="Could not load activity".to_string()
                        message=error.message.clone()
                        detail=error.detail.clone()
                        on_retry=Callback::new(move |_| state.reload_activity())
                    />
                }
                .into_any(),
                Load::Ready(entries) => ready_activity(state, entries),
            }}
        </div>
    }
}

fn ready_activity(state: AppState, entries: Vec<ActivityEntry>) -> AnyView {
    if entries.is_empty() {
        return view! {
            <EmptyState
                icon="history"
                title="No changes yet"
                message="Uninstalls, updates and repository refreshes run from Stacer Plus are recorded here with their full output."
            >
                <button
                    type="button"
                    class="btn btn--primary"
                    on:click=move |_| state.navigate(Route::Installed)
                >
                    <Icon name="package" size=18 />
                    "Open installed software"
                </button>
            </EmptyState>
        }
        .into_any();
    }

    let count = entries.len();
    view! {
        <p class="result-count">{pluralize(count, "change", "changes")} " recorded, newest first"</p>
        <ol class="activity-list">
            {entries
                .into_iter()
                .map(|entry| view! { <li class="activity-item">{activity_card(entry)}</li> })
                .collect::<Vec<_>>()}
        </ol>
    }
    .into_any()
}

fn activity_card(entry: ActivityEntry) -> AnyView {
    let success = entry.success;
    let action = action_label(&entry.action).to_string();
    let source = entry.source;
    let title = entry.display_name.clone();
    let summary = entry.summary.clone();
    let when_abs = format_timestamp(entry.timestamp_ms);
    let when_rel = relative_time(entry.timestamp_ms);
    let duration = format_duration_ms(entry.duration_ms);
    let log_lines = entry.log.clone();
    let line_count = log_lines.len();
    let exit_text = match entry.exit_code {
        Some(code) => format!("exit code {code}"),
        None => "did not complete".to_string(),
    };
    let target = entry.target.clone();
    let icon_name = if success { "check" } else { "x" };
    let icon_class = if success {
        "state-icon state-icon--ok"
    } else {
        "state-icon state-icon--error"
    };

    let log_view: AnyView = if line_count > 0 {
        let text = log_lines.join("\n");
        view! {
            <details class="activity-log">
                <summary>
                    <Icon name="terminal" size=16 />
                    <span>{format!("View output ({})", pluralize(line_count, "line", "lines"))}</span>
                </summary>
                <pre class="log" tabindex="0">{text}</pre>
            </details>
        }
        .into_any()
    } else {
        view! { <p class="muted-note">"No output was recorded."</p> }.into_any()
    };

    view! {
        <article class="activity-card" class:activity-card--failed=!success>
            <span class=icon_class aria-hidden="true"><Icon name=icon_name size=20 /></span>
            <div class="activity-main">
                <div class="activity-head-line">
                    <h2 class="activity-title">
                        <span class="activity-action">{action}</span>
                        <span class="activity-target">{title}</span>
                    </h2>
                    <time class="activity-time" title=when_abs.clone()>{when_rel}</time>
                </div>
                <p class="activity-summary">{summary}</p>
                <div class="activity-meta">
                    <span class=badge_class(source)>{source_label(source)}</span>
                    <span class="meta-item">{when_abs}</span>
                    <span class="meta-item">{duration}</span>
                    {(!success).then(|| view! { <span class="meta-item meta-fail">{exit_text}</span> })}
                    <span class="meta-item meta-mono">{target}</span>
                </div>
                {log_view}
            </div>
        </article>
    }
    .into_any()
}
