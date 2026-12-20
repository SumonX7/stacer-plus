# Changelog

All notable changes to Stacer Plus are documented in this file.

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
