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

- **Dashboard** — openSUSE release, installation date and OS age, kernel, GNOME version, CPU, memory, swap, root disk usage, largest installed packages and the status of each package source. Estimates and stale readings are labelled.
- **System Cleaner** — scans browser caches, package caches, trash, thumbnails and logs, and removes only the categories you tick after a confirmation step. Also offers Clean RAM.
- **Startup Apps** — lists XDG autostart entries, lets you enable, disable, add or remove them.
- **Services** — lists systemd units with their state, and starts, stops, restarts, enables or disables them.
- **Processes** — lists running processes with CPU, memory, status and uptime; search, sort, and end or force-kill a process after confirming.
- **Resources** — live CPU (overall and per core), memory, swap, disk and network usage, refreshed every two seconds.
- **Installed** — each record appears in one tab: System, RPM, Flatpak, Local, or Snap when available. System records retain their RPM source. The user-installed filter includes packages marked explicit by the OS installer. Flatpak and Local open on apps; use the view selector for runtimes, broken launchers or leftovers.
- **Updates** — **Check again** uses local RPM metadata; **Refresh metadata** retrieves repository lists. Search filters the display. The review covers the entire selected source, including hidden results. Full distribution upgrades and unused Flatpak runtime cleanup have separate reviews.
- **Find fastest mirror** — compare supported Slowroll OSS and Packman mirrors on request. Service-managed OSS stays unchanged. Review a Packman URL change or restore the saved URL after a successful check.
- **Activity** — the latest 100 package and snapshot operations with status, duration and up to 400 log lines each.
- **Shortcuts / About** — keyboard shortcuts and version information.

## Safety model

- An incomplete source check blocks updates for that source. Updates and unused runtime cleanup require confirmation and a fresh check. A changed plan requires a new review. Flatpak cleanup uses `libflatpak.so.0` to inspect both user and system installations. Only the reviewed runtime references can be removed from their respective installations.
- Use the system-installed RPM for RPM removal and updates. A polkit request starts a worker in `/usr/bin/stacer-plus` for the selected operation. It runs a Zypper dry run, waits up to three minutes for confirmation and rechecks the plan. Removal also stops on protected dependencies. No password is stored.
- Local removal is limited to verified AppImages in `~/Applications`, the supported Zed bundle and the broken ML AI Code launcher. Review the exact paths before moving them to Trash. The review expires after three minutes. There is no permanent deletion fallback. `/opt/ZCode`, profiles, settings and projects are excluded.
- Packman mirror reviews expire after five minutes. If the live configuration conflicts with the saved backup, Stacer Plus stops and leaves both files in place.
- Cleaning asks for confirmation and reports estimated savings. Trash is opt-in.
- Only one operation runs at a time; the window cannot close while one is running.
- System-critical packages (kernel, systemd, glibc, zypper, GNOME shell, …) are protected from removal.
- Commands are executed directly with argument lists, never through a shell string, and package names are validated before use.
- Privileged steps go through the system's own openSUSE authorisation prompt (polkit / zypper), not a stored password.

## Verify the 1.2.5 RPM

Obtain the expected RPM SHA-256 from a trusted, independent source and set `STACER_PLUS_SHA256` to that 64-digit hexadecimal value. From the source directory, verify a local package without installing it:

```sh
./install.sh --verify-only ../Stacer.Plus-1.2.5-1.x86_64.rpm
```

The script checks the SHA-256, RPM digests, package name, version, release and architecture. Omitting the file path requests the `v1.2.5` GitHub release asset. Omitting `--verify-only` requests installation through Zypper or DNF after verification. A failed check or installation stops the script.

The local 1.2.5 RPM is unsigned. A checksum supplied alongside a package can detect file damage but cannot authenticate the publisher. Keep package manager signature checks enabled; they may reject this RPM.

## Project layout

| Path | Contents |
| --- | --- |
| `src-tauri/` | Tauri 2 backend: commands, package-source adapters (zypper, flatpak, snap), operations, protection rules, system info, activity log, and `stacer/` optimizer modules (metrics, cleaner, processes, services, startup apps) |
| `shared/` | Types and IPC contracts shared between backend and UI |
| `ui/` | Leptos UI compiled to WebAssembly; styles are in `ui/styles/`, and `ui/index.template.html` is the Trunk page template |
| `web/` | Built web assets embedded into the Tauri binary and served by the preview |

## Build and run

The locked Linux dependencies require Rust 1.94 or newer. The web build also requires the `wasm32-unknown-unknown` target. On openSUSE Tumbleweed:

```sh
sudo zypper install rust cargo nodejs npm trunk webkit2gtk3-devel gtk3-devel librsvg-devel patchelf rpm-build
npm ci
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
cargo test --workspace --locked
# Optional read-only checks of the local RPM cache and Flatpak installations:
cargo test -p stacer-plus --lib --locked -- --ignored --nocapture
```

## Notes

- Stacer Plus talks to the system through `zypper`, `flatpak` and `snap`, and through `rpm`, `systemctl`, `ps` and `/proc` for the optimizer pages; a source whose tool is not installed is shown as unavailable instead of failing the whole list.
- Flatpak operations are scoped to the user or system installation the app came from.
- Cleaning, service changes and process signals may prompt for administrator permission through polkit on system-wide changes.
- The UI can also be previewed in a plain browser, but package listing and actions require the Tauri backend.
