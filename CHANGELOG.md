# Changelog

All notable changes to Stacer Plus are documented in this file.

## [1.2.5] - 2026-12-31

- Split Installed into System, RPM, Flatpak and Local tabs, plus Snap when available. Each record counts once. Added per-tab filters, keyboard navigation and separate views for runtimes, broken launchers and leftovers.
- Added verified, review-first handling for local AppImages, the Zed bundle and the broken ML AI Code launcher. Ownership, exact paths, launcher contents and shared-file use are checked again before moving only approved files to Trash. `/opt/ZCode`, profiles, projects and settings are preserved.
- Added separate RPM workers for removal and updates, with cancellation, a three-minute confirmation timeout and a fresh Zypper simulation. The UI explains why boot, login, package management and signing key records are protected and shows the full update count even when search hides results.
- Added cached RPM download sizes, decimal MB totals, progress reporting, incomplete-source safeguards, a separate Slowroll distribution-upgrade review and post-operation status messages. Each review rechecks the selected source.
- Added a read-only scan for unused Flatpak runtimes in both user and system installations. Cleanup requires confirmation and a matching second scan, then removes only the reviewed references from their original installations.
- Corrected live telemetry and dashboard accounting for physical and logical CPUs, process leaders, disk free-space semantics, interface resets and layered network devices. Added estimated installation date and OS age fields with stale-sample handling.
- Packaged the Clean RAM helper as a regular executable with an `auth_admin` polkit action. Removed the automatic authorization rule and prevented retries after cancellation.
- Blocked unsafe cache roots and unsuitable rollback targets, split large cleanups into batches and preserved unreadable activity history. Startup Apps distinguishes overrides from user entries. Services reports errors and asks for confirmation before disruptive changes.
- Added opt-in mirror probes for supported Slowroll and Packman endpoints with freshness checks, review, reversible Packman changes and preservation of service-managed openSUSE repositories.
- Fixed narrow-window Installed filter clipping and refreshed the release build with the final WebAssembly bundle.
- Set the minimum Rust version to 1.94 for the locked Linux dependencies. The release workflow checks out the requested tag, validates versions, runs locked tests and builds, and checks package metadata and checksums before uploading without overwriting existing assets.
- Updated `install.sh` to require an independently trusted `STACER_PLUS_SHA256`, verify RPM digests and identity, and support `--verify-only`. Downloads use the versioned release URL. Removed the unsigned-install bypass and automatic portable fallback.

### Verification

- `cargo test --workspace --locked --offline --quiet`: 175 passed (142 backend, 3 shared, 30 UI), 0 failed. Both optional read-only checks passed separately with `cargo test -p stacer-plus --lib --locked --offline -- --ignored --nocapture`.
- `rpm -Kv` verified the header and payload digests of the unsigned x86_64 RPM. WebKitGTK checks used simulated IPC. Live installations, package changes, repository edits and rollbacks were excluded from testing.

## [1.2.4] - 2026-12-27

- Show desktop apps and launchers first in Installed. Parse simple `env KEY=value` prefixes and quoted paths without running them. Identify missing local executables in a separate read-only **Launcher only** view, outside the installed desktop app count.
- Resolve additional icon sizes, active GNOME themes, bundled application icons and Flatpak icons. Use launcher logos in Updates even before Installed has been opened. Use a package symbol for software without an app icon.
- Use one polkit authorization per RPM removal. The headless worker handles preview, dependency option changes, final recheck and removal for one exact target. Cancellation, disconnection, inactivity or a changed plan stop the flow. A system RPM installation is required for this operation.
- Search updates and filter by source. Show the local check time, incomplete scans, more informative Zypper errors, installed and available versions, architecture and full source-wide action counts. Do not report zero security updates when metadata lacks security information.

## [1.2.3] - 2026-12-27

### Installed software
- Open Installed on **All packages**. Filter desktop apps independently from explicit and automatic RPM install reasons. Dashboard cards open their corresponding views.
- Match Zypper `i+` and `i` rows by name, normalized edition and architecture. Combine matching repositories; do not treat them as proof of the original source. Keep a read-only RPM inventory without Zypper.
- Discover nested XDG launchers, respect user overrides, desktop eligibility and hidden entries, and search alternate launcher names. Flag missing RPM launchers. Detect local native binaries and AppImages from direct launchers without counting script shortcuts as apps.
- Use scoped Flatpak refs and versioned RPM IDs. Clear stale selections when filtering. Export the additional metadata to CSV.
- Use `--system` and `--user` consistently for Flatpak inventory, version lookup, removal and updates. Include runtimes and extensions as read-only records.

### Removal and updates
- Stop inferring uninstall safety from GUI launchers. Show the exact removal target and require a Zypper dry run before RPM removal. Check the plan again at confirmation and block changed plans or protected removals.
- Parse nested and legacy Zypper update lists without including blocked patches. Distinguish incomplete scans from empty lists and pass license options after the update or distribution-upgrade subcommand.
- Reload inventory, updates and snapshots after package operations and on global refresh. Manual scans bypass stale results. Clarify source-wide updates and propagate failed Flatpak cleanup outcomes.

### System tools and distribution
- Preserve developer cache roots and report skipped items. Trash is opt-in, with metadata cleanup after successful removal. Journal savings are estimates accounting for retention.
- Merge loaded services with installed unit files, preserve systemd states and restrict controls accordingly. Load process arguments, honor XDG autostart precedence and use recent packets to determine network activity.
- Protect running optimizer actions from premature window close. Describe Activity's actual history and output limits.
- Verify the installed binary before creating launchers or reporting success. Find workspace build outputs and include RPM artifacts in the release workflow.

## [1.2.2] - 2026-12-20

### Architecture
- Migrated Stacer Plus to a full Rust workspace: Tauri 2 backend (`src-tauri/`), shared IPC types (`shared/`), and Leptos WebAssembly UI (`ui/` -> `web/`).

### Redesigned
- **Resources tab layout**: replaced uneven 2-column panels and mismatched KPI boxes with a unified 4-column hairline-divided summary strip, a full-width 4-column multi-row Processor core grid (no orphan cells on 4/8/12/16-thread CPUs), side-by-side equal-height Memory & Swap and Network panels, and a 2-column Storage grid.
- Fixed the responsive CSS media-query cascade conflict between `900px` and `760px` and switched Resources labels to sentence case with tabular numerals.
- Corrected misleading labels: Memory summary no longer displays swap as the denominator of RAM usage, and Network summary counts interfaces with actual traffic (`N active of M interfaces`) instead of marking idle interfaces active.

### Fixed
- **Startup Apps toggle**: fixed IPC field mismatch (`filePath` vs `file_path`) that prevented toggling startup entries; hid the delete button on read-only system-wide entries.
- **Btrfs duplicate volumes**: deduplicated disks by `(device, filesystem, total_space)` so Btrfs subvolumes on the same partition appear once under `/` (or the shortest mount path) instead of repeating seven times.
- **Process signal safety**: rejected `pid > i32::MAX as u32` before converting to `i32` for `kill(2)` and resolved `kill` via `find_program`.
- **Services parsing**: enforced `LC_ALL=C`/`LANG=C` for `systemctl` calls and stripped systemd 255+ failed-unit `×` prefixes alongside `●`.
- **Snapshots CSV parsing**: parsed columns from the Snapper CSV header instead of hardcoded indices and stopped marking snapshots active merely because their description contains the word `"active"`.
- **System Cleaner accuracy**: eliminated double-counting of `~/.cache/pip`, avoided following symlinks during scan, computed recursive sizes for `/var/crash` subdirectories, enforced `LC_ALL=C`/`LANG=C` on `journalctl`, skipped bogus `"files"` results when only journal vacuum runs, filtered empty categories from selection, and excluded the synthetic `"journalctl"` path from file counts.
- **Desktop entry handling**: restricted Startup App parsing, toggling, and editing to `[Desktop Entry]` using `strip_prefix` so `[Desktop Action ...]` sections stay intact.
- **Dashboard dark mode contrast**: added explicit `color: var(--heading)` and `color: var(--text)` rules on `.pulse-*`, `.stat-value`, `.summary-value`, and `.panel` so metrics stay readable in dark mode; wired `.dash-headline` class and removed the duplicate loading hero skeleton.
- **Concurrency & UI polish**: added monotonic sequence counters to temp files in `activity.rs` and `packages.rs`, removed stale `OnceLock` caching on `source_statuses()`, fixed `cleanup_flatpak_unused` handling when no user Flatpak installation exists, moved `blocking_save_file()` into `spawn_blocking`, added monotonic toast IDs, delayed the first metrics poll tick to avoid startup double-fetch, mapped `dist-upgrade`/`cleanup`/`rollback` in `action_label`, disabled reload buttons while loading, enabled sidebar vertical scrolling on short windows, improved dark-mode select chevron contrast, and cleared all Rust compiler warnings.

### Security
- Restricted `90-stacer-plus.rules` polkit rule to active local sessions (`subject.active && subject.local`) and updated `com.spark.stacerplus.policy` to `<allow_any>no</allow_any>` and `<allow_inactive>no</allow_inactive>`.
- Replaced the `pkexec sh -c` RAM-clean fallback with `libc::sync()` and shell-free `pkexec tee /proc/sys/vm/drop_caches`.
- Neutralized spreadsheet formula prefixes (`=`, `+`, `-`, `@`, `\t`, `\r`) in CSV inventory exports.

### Verification
- `cargo test --workspace`: 53 passed, 0 failed (`46` backend, `3` shared, `4` UI).
- `cargo tauri build --bundles rpm`: built `Stacer.Plus-1.2.2-1.x86_64.rpm`.
- Visual check in Light (`1240x820`, `860x820`) and Dark (`1240x820`) modes with zero console errors.

## [1.2.1] - 2026-11
- High-contrast sidebar icons for light theme and full-bleed dock squircle icon.
- Added universal one-line installer script (`install.sh`).
- GNOME 50 / WhiteSur icon optimization, single-press RAM clean helper, and dashboard theme switcher.

## [1.2.0] - 2026-11
- Initial release of Stacer Plus (Rust + Tauri v2) with modern squircle icon, `stacer-plus` binary name, and openSUSE RPM build support.
