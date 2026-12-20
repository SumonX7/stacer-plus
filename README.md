# Stacer Plus

Modern Linux system optimizer, cleaner and app manager for openSUSE Tumbleweed with GNOME 51+, built in Rust with Tauri 2 and a Leptos (WebAssembly) interface.

Stacer Plus combines the Stacer Plus optimizer tools with the App Manager features in one window: a live dashboard, system cleaner, startup app, service and process management, live resource monitoring, and installed software management from RPM (zypper), Flatpak and Snap. Nothing is removed or changed until you confirm.

## Screenshots

| Dashboard (Light) | Dashboard (Dark) |
| --- | --- |
| ![Dashboard light mode](docs/screenshots/01-dashboard.jpg) | ![Dashboard dark mode](docs/screenshots/10-dashboard-dark.png) |

| System Details & Largest Packages | System Cleaner |
| --- | --- |
| ![Dashboard details](docs/screenshots/02-dashboard-details.png) | ![System Cleaner](docs/screenshots/03-system-cleaner.png) |

| Startup Apps | Services |
| --- | --- |
| ![Startup Apps](docs/screenshots/04-startup-apps.png) | ![Services](docs/screenshots/05-services.png) |

| Processes | Resources |
| --- | --- |
| ![Processes](docs/screenshots/06-processes.png) | ![Resources](docs/screenshots/07-resources.png) |

| Installed Software | Activity |
| --- | --- |
| ![Installed software](docs/screenshots/08-installed-software.png) | ![Activity](docs/screenshots/09-activity.png) |

## What it does

- **Dashboard** — openSUSE release, kernel, GNOME version, CPU, memory, swap, root disk usage, largest installed packages and the status of each package source.
- **System Cleaner** — scans browser caches, package caches, trash, thumbnails and logs, and removes only the categories you tick after a confirmation step. Also offers Clean RAM.
- **Startup Apps** — lists XDG autostart entries, lets you enable, disable, add or remove them.
- **Services** — lists systemd units with their state, and starts, stops, restarts, enables or disables them.
- **Processes** — lists running processes with CPU, memory, status and uptime; search, sort, and end or force-kill a process after confirming.
- **Resources** — live CPU (overall and per core), memory, swap, disk and network usage, refreshed every two seconds.
- **Installed** — apps and system packages from RPM, Flatpak and Snap. Search, filter by source, sort, inspect details, export to CSV, and uninstall apps. Protected system packages are flagged and cannot be removed.
- **Updates** — pending updates grouped by source, with security updates marked. Refresh, select, and install updates.
- **Activity** — history of every operation with its exit status, duration and full command output.
- **Shortcuts / About** — keyboard shortcuts and version information.

## Safety model

- Every install, update or removal first shows the exact command Stacer Plus will run.
- Cleaning asks for confirmation and shows how many files and how much space will be removed.
- Only one operation runs at a time; the window cannot close while one is running.
- System-critical packages (kernel, systemd, glibc, zypper, GNOME shell, …) are protected from removal.
- Commands are executed directly with argument lists, never through a shell string, and package names are validated before use.
- Privileged steps go through the system's own openSUSE authorisation prompt (polkit / zypper), not a stored password.

## Project layout

| Path | Contents |
| --- | --- |
| `src-tauri/` | Tauri 2 backend: commands, package-source adapters (zypper, flatpak, snap), operations, protection rules, system info, activity log, and `stacer/` optimizer modules (metrics, cleaner, processes, services, startup apps) |
| `shared/` | Types and IPC contracts shared between backend and UI |
| `ui/` | Leptos UI compiled to WebAssembly; `ui/styles/app.css` is the stylesheet, `ui/index.template.html` is the Trunk page template |
| `web/` | Built web assets embedded into the Tauri binary and served by the preview |

## Build and run

Requirements on openSUSE Tumbleweed:

```sh
sudo zypper install rust cargo nodejs npm trunk webkit2gtk3-devel gtk3-devel librsvg-devel patchelf rpm-build
npm install
```

Development (hot-reloading UI in the browser on port 3000):

```sh
npm run dev
```

Full desktop app:

```sh
npm run tauri dev
```

Release build and installers:

```sh
npm run build          # builds web/ with trunk
npm run bundle:rpm     # produces an .rpm
npm run bundle:deb     # produces a .deb
```

Packages are written to `target/release/bundle/`.

## Tests

```sh
cargo test -p stacer-plus-shared
cargo test -p stacer-plus          # backend unit tests (parsers, protection, operations, cleaner, metrics)
cargo test -p stacer-plus-ui       # UI formatting and monogram tests
```

## Notes

- Stacer Plus talks to the system through `zypper`, `flatpak` and `snap`, and through `rpm`, `systemctl`, `ps` and `/proc` for the optimizer pages; a source whose tool is not installed is shown as unavailable instead of failing the whole list.
- Flatpak operations are scoped to the user or system installation the app came from.
- Cleaning, service changes and process signals may prompt for administrator permission through polkit on system-wide changes.
- The UI can also be previewed in a plain browser, but package listing and actions require the Tauri backend.
