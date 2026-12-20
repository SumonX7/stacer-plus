use leptos::prelude::*;

#[component]
pub fn Logo(#[prop(optional, into)] class: String) -> impl IntoView {
    view! {
        <svg class=class viewBox="0 0 512 512" role="img" aria-label="Stacer Plus logo" focusable="false">
            <rect x="24" y="24" width="464" height="464" rx="104" fill="#141A24"></rect>
            <rect x="24" y="24" width="464" height="464" rx="104" fill="none" stroke="#2E3A52" stroke-width="6"></rect>
            <path d="M132 300 A138 138 0 1 1 380 300" fill="none" stroke="#253049" stroke-width="34" stroke-linecap="round"></path>
            <path d="M132 300 A138 138 0 0 1 322 160" fill="none" stroke="#1F5FD0" stroke-width="34" stroke-linecap="round"></path>
            <circle cx="256" cy="286" r="20" fill="#F6F7F9"></circle>
            <path d="M256 286 L308 214" stroke="#F6F7F9" stroke-width="18" stroke-linecap="round"></path>
            <path d="M96 356 H184 L212 310 L246 396 L280 330 L302 356 H416" fill="none" stroke="#4C8BF0" stroke-width="22" stroke-linecap="round" stroke-linejoin="round"></path>
        </svg>
    }
}

#[component]
pub fn Icon(name: &'static str, #[prop(optional)] size: Option<u32>) -> impl IntoView {
    let size = size.unwrap_or(20);
    let inner = match name {
        "gauge" => view! {
            <path d="m12 14 4-4"></path>
            <path d="M3.34 19a10 10 0 1 1 17.32 0"></path>
        }.into_any(),
        "package" => view! {
            <path d="m7.5 4.27 9 5.15"></path>
            <path d="M21 8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16Z"></path>
            <path d="m3.3 7 8.7 5 8.7-5"></path>
            <path d="M12 22V12"></path>
        }.into_any(),
        "refresh" => view! {
            <path d="M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8"></path>
            <path d="M21 3v5h-5"></path>
            <path d="M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16"></path>
            <path d="M8 16H3v5"></path>
        }.into_any(),
        "history" => view! {
            <path d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"></path>
            <path d="M3 3v5h5"></path>
            <path d="M12 7v5l4 2"></path>
        }.into_any(),
        "search" => view! {
            <circle cx="11" cy="11" r="8"></circle>
            <path d="m21 21-4.3-4.3"></path>
        }.into_any(),
        "x" => view! {
            <path d="M18 6 6 18"></path>
            <path d="m6 6 12 12"></path>
        }.into_any(),
        "download" => view! {
            <path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"></path>
            <polyline points="7 10 12 15 17 10"></polyline>
            <line x1="12" x2="12" y1="15" y2="3"></line>
        }.into_any(),
        "trash" => view! {
            <path d="M3 6h18"></path>
            <path d="M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6"></path>
            <path d="M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2"></path>
            <line x1="10" x2="10" y1="11" y2="17"></line>
            <line x1="14" x2="14" y1="11" y2="17"></line>
        }.into_any(),
        "chevron-right" => view! { <path d="m9 18 6-6-6-6"></path> }.into_any(),
        "shield-check" => view! {
            <path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"></path>
            <path d="m9 12 2 2 4-4"></path>
        }.into_any(),
        "shield-alert" => view! {
            <path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"></path>
            <path d="M12 8v4"></path>
            <path d="M12 16h.01"></path>
        }.into_any(),
        "lock" => view! {
            <rect width="18" height="11" x="3" y="11" rx="2" ry="2"></rect>
            <path d="M7 11V7a5 5 0 0 1 10 0v4"></path>
        }.into_any(),
        "plus" => view! {
            <path d="M5 12h14"></path>
            <path d="M12 5v14"></path>
        }.into_any(),
        "rocket" => view! {
            <path d="M4.5 16.5c-1.5 1.26-2 5-2 5s3.74-.5 5-2c.71-.84.7-2.13-.09-2.91a2.18 2.18 0 0 0-2.91-.09z"></path>
            <path d="m12 15-3-3a22 22 0 0 1 2-3.95A12.88 12.88 0 0 1 22 2c0 2.72-.78 7.5-6 11a22.35 22.35 0 0 1-4 2z"></path>
            <path d="M9 12H4s.55-3.03 2-4c1.62-1.08 5 0 5 0"></path>
            <path d="M12 15v5s3.03-.55 4-2c1.08-1.62 0-5 0-5"></path>
        }.into_any(),
        "activity" => view! {
            <path d="M22 12h-4l-3 9L9 3l-3 9H2"></path>
        }.into_any(),
        "settings" => view! {
            <path d="M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0l-.15-.08a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.1a2 2 0 0 1 1 1.72v.51a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.39a2 2 0 0 0-.73-2.73l-.15-.08a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2z"></path>
            <circle cx="12" cy="12" r="3"></circle>
        }.into_any(),
        "arrow-right" => view! {
            <path d="M5 12h14"></path>
            <path d="m12 5 7 7-7 7"></path>
        }.into_any(),
        "arrow-left" => view! {
            <path d="m12 19-7-7 7-7"></path>
            <path d="M19 12H5"></path>
        }.into_any(),
        "hard-drive" => view! {
            <line x1="22" x2="2" y1="12" y2="12"></line>
            <path d="M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z"></path>
            <line x1="6" x2="6.01" y1="16" y2="16"></line>
            <line x1="10" x2="10.01" y1="16" y2="16"></line>
        }.into_any(),
        "cpu" => view! {
            <rect width="16" height="16" x="4" y="4" rx="2"></rect>
            <rect width="6" height="6" x="9" y="9" rx="1"></rect>
            <path d="M15 2v2"></path><path d="M15 20v2"></path>
            <path d="M2 15h2"></path><path d="M2 9h2"></path>
            <path d="M20 15h2"></path><path d="M20 9h2"></path>
            <path d="M9 2v2"></path><path d="M9 20v2"></path>
        }.into_any(),
        "check" => view! { <path d="M20 6 9 17l-5-5"></path> }.into_any(),
        "alert" => view! {
            <path d="m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3"></path>
            <path d="M12 9v4"></path>
            <path d="M12 17h.01"></path>
        }.into_any(),
        "info" => view! {
            <circle cx="12" cy="12" r="10"></circle>
            <path d="M12 16v-4"></path>
            <path d="M12 8h.01"></path>
        }.into_any(),
        "sun" => view! {
            <circle cx="12" cy="12" r="4"></circle>
            <path d="M12 2v2"></path><path d="M12 20v2"></path>
            <path d="m4.93 4.93 1.41 1.41"></path><path d="m17.66 17.66 1.41 1.41"></path>
            <path d="M2 12h2"></path><path d="M20 12h2"></path>
            <path d="m6.34 17.66-1.41 1.41"></path><path d="m19.07 4.93-1.41 1.41"></path>
        }.into_any(),
        "moon" => view! {
            <path d="M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z"></path>
        }.into_any(),
        "keyboard" => view! {
            <path d="M10 8h.01"></path><path d="M12 12h.01"></path><path d="M14 8h.01"></path>
            <path d="M16 12h.01"></path><path d="M18 8h.01"></path><path d="M6 8h.01"></path>
            <path d="M7 16h10"></path><path d="M8 12h.01"></path>
            <rect width="20" height="16" x="2" y="4" rx="2"></rect>
        }.into_any(),
        "clock" => view! {
            <circle cx="12" cy="12" r="10"></circle>
            <polyline points="12 6 12 12 16 14"></polyline>
        }.into_any(),
        "terminal" => view! {
            <polyline points="4 17 10 11 4 5"></polyline>
            <line x1="12" x2="20" y1="19" y2="19"></line>
        }.into_any(),
        "list-filter" => view! {
            <path d="M3 6h18"></path>
            <path d="M7 12h10"></path>
            <path d="M10 18h4"></path>
        }.into_any(),
        "monitor" => view! {
            <rect width="20" height="14" x="2" y="3" rx="2"></rect>
            <line x1="8" x2="16" y1="21" y2="21"></line>
            <line x1="12" x2="12" y1="17" y2="21"></line>
        }.into_any(),
        "spark" => view! {
            <path d="M12 3v3"></path><path d="M12 18v3"></path>
            <path d="M3 12h3"></path><path d="M18 12h3"></path>
            <path d="m5.6 5.6 2.1 2.1"></path><path d="m16.3 16.3 2.1 2.1"></path>
            <circle cx="12" cy="12" r="3"></circle>
        }.into_any(),
        _ => view! { <circle cx="12" cy="12" r="9"></circle> }.into_any(),
    };

    view! {
        <svg
            class="icon"
            width=size
            height=size
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            stroke-width="1.8"
            stroke-linecap="round"
            stroke-linejoin="round"
            aria-hidden="true"
            focusable="false"
        >
            {inner}
        </svg>
    }
}
