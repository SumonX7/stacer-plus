use leptos::prelude::*;
use leptos::task::spawn_local;
use stacer_plus_shared::{PackageSource, SourceStatus};

use crate::icons::Icon;

#[component]
pub fn PageHead(
    #[prop(into)] title: String,
    #[prop(optional, into)] subtitle: String,
    children: Children,
) -> impl IntoView {
    view! {
        <header class="page-head">
            <div class="page-head-text">
                <h1>{title}</h1>
                {( !subtitle.is_empty() ).then(|| view! { <p class="page-sub">{subtitle}</p> })}
            </div>
            <div class="page-actions">{children()}</div>
        </header>
    }
}

#[component]
pub fn Fact(
    label: &'static str,
    #[prop(into)] value: String,
    #[prop(optional)] mono: bool,
) -> impl IntoView {
    view! {
        <div class="fact">
            <dt>{label}</dt>
            <dd class:fact-mono=mono>{value}</dd>
        </div>
    }
}

#[derive(serde::Serialize)]
struct IconRequest<'a> {
    id: &'a str,
}

#[component]
pub fn AppIcon(
    id: String,
    #[prop(into)] label: String,
    #[prop(optional)] large: bool,
    #[prop(optional)] package_fallback: bool,
) -> impl IntoView {
    let data = RwSignal::new(None::<String>);
    let request_id = id.clone();
    spawn_local(async move {
        if let Ok(Some(uri)) = crate::bridge::call::<Option<String>>(
            "get_app_icon",
            crate::bridge::args(&IconRequest { id: &request_id }),
        )
        .await
        {
            let _ = data.try_set(Some(uri));
        }
    });
    let tile_class = if large {
        "mono mono--lg app-icon"
    } else {
        "mono app-icon"
    };
    let tone_class = format!("tone-{}", crate::format::tone_for(&label));
    let fallback = crate::format::monogram(&label);
    let pixels: u32 = if large { 52 } else { 34 };

    view! {
        <span
            class=format!("{tile_class} {tone_class}")
            class:app-icon--image=move || data.get().is_some()
            aria-hidden="true"
        >
            {move || match data.get() {
                Some(uri) => view! {
                    <img
                        class="app-icon-img"
                        src=uri
                        alt=""
                        width=pixels
                        height=pixels
                        loading="lazy"
                        decoding="async"
                        on:error=move |_| { let _ = data.try_set(None); }
                    />
                }.into_any(),
                None if package_fallback => view! { <Icon name="package" size=19 /> }.into_any(),
                None => view! { <span class="app-icon-fallback">{fallback.clone()}</span> }.into_any(),
            }}
        </span>
    }
}

#[component]
pub fn EmptyState(
    icon: &'static str,
    #[prop(into)] title: String,
    #[prop(into)] message: String,
    children: Children,
) -> impl IntoView {
    view! {
        <div class="panel state-panel state-panel--empty">
            <span class="state-icon state-icon--neutral"><Icon name=icon size=26 /></span>
            <h2>{title}</h2>
            <p>{message}</p>
            <div class="state-actions">{children()}</div>
        </div>
    }
}

#[component]
pub fn SourceStatusList(statuses: Vec<SourceStatus>) -> impl IntoView {
    view! {
        <ul class="source-list">
            {statuses.into_iter().map(|status| {
                let hint = match status.source {
                    PackageSource::Rpm => "rpm zypper",
                    PackageSource::Flatpak => "flatpak",
                    PackageSource::Snap => "snapd",
                    PackageSource::Local => "Local files",
                };
                let detail = status.detail.clone().unwrap_or_else(|| {
                    if status.available {
                        "Ready.".to_string()
                    } else {
                        format!("Not found on this system. Install it with: sudo zypper install {hint}")
                    }
                });
                let name = match status.version.clone() {
                    Some(version) if status.available => format!("{} · {version}", status.source.label()),
                    _ => status.source.label().to_string(),
                };
                view! {
                    <li class="source-item" class:is-missing=!status.available>
                        <span class=format!("source-mark source-mark--{}", status.source.key()) aria-hidden="true"></span>
                        <span class="source-body">
                            <span class="source-name">{name}</span>
                            <span class="source-detail">{detail}</span>
                        </span>
                        <span class=format!("badge {}", if status.available { "badge--ok" } else { "badge--muted" })>
                            {if status.available { "Available" } else { "Unavailable" }}
                        </span>
                    </li>
                }
            }).collect::<Vec<_>>()}
        </ul>
    }
}

pub fn badge_class(source: PackageSource) -> String {
    format!("badge badge--{}", source.key())
}

#[component]
pub fn ErrorPanel(
    title: String,
    message: String,
    detail: Option<String>,
    #[prop(into)] on_retry: Callback<()>,
    #[prop(optional, into)] retry_label: Option<String>,
) -> impl IntoView {
    let retry_label = retry_label.unwrap_or_else(|| "Try again".to_string());
    view! {
        <div class="panel state-panel state-panel--error" role="alert">
            <span class="state-icon state-icon--error"><Icon name="alert" size=24 /></span>
            <h2>{title}</h2>
            <p>{message}</p>
            {detail.map(|text| view! { <p class="state-detail">{text}</p> })}
            <button type="button" class="btn btn--primary" on:click=move |_| on_retry.run(())>
                <Icon name="refresh" size=18 />
                {retry_label}
            </button>
        </div>
    }
}

#[component]
pub fn Spinner(#[prop(optional, into)] class: String) -> impl IntoView {
    view! { <span class=format!("spinner {class}") aria-hidden="true"></span> }
}

#[component]
pub fn SkeletonRows(#[prop(default = 6)] rows: usize) -> impl IntoView {
    view! {
        <div class="skeleton-list" aria-hidden="true">
            {(0..rows).map(|index| {
                view! {
                    <div class="skeleton-row">
                        <span class="skeleton skeleton--tile"></span>
                        <span class="skeleton-lines">
                            <span class="skeleton skeleton--line" style=format!("width: {}%", 38 + (index % 3) * 9)></span>
                            <span class="skeleton skeleton--line skeleton--short" style=format!("width: {}%", 56 + (index % 2) * 10)></span>
                        </span>
                    </div>
                }
            }).collect::<Vec<_>>()}
        </div>
    }
}
