use stacer_plus_shared::ServiceItem;
use std::collections::HashMap;
use std::process::Command;

pub struct ServiceManager;

impl ServiceManager {
    fn parse_unit_lines(runtime: Option<&str>, files: &str) -> Vec<ServiceItem> {
        // Unit files can be installed without ever being loaded by the manager.
        let mut units = HashMap::new();
        for line in files.lines() {
            let mut parts = line.split_whitespace();
            let (Some(unit), Some(state)) = (parts.next(), parts.next()) else {
                continue;
            };
            if !unit.ends_with(".service") {
                continue;
            }
            let known = runtime.is_some() && state != "alias" && !unit.ends_with("@.service");
            units.insert(
                unit,
                ServiceItem {
                    unit: unit.into(),
                    load: if runtime.is_some() {
                        "not-loaded"
                    } else {
                        "unknown"
                    }
                    .into(),
                    active: if known { "inactive" } else { "unknown" }.into(),
                    sub: String::new(),
                    description: String::new(),
                    is_enabled: matches!(state, "enabled" | "enabled-runtime"),
                    unit_file_state: state.into(),
                },
            );
        }

        for line in runtime.unwrap_or_default().lines() {
            let line = line.trim_start().trim_start_matches(['●', '○', '×', '*']);
            let mut parts = line.split_whitespace();
            let (Some(unit), Some(load), Some(active), Some(sub)) =
                (parts.next(), parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            if !unit.ends_with(".service") {
                continue;
            }
            let service = units.entry(unit).or_insert_with(|| ServiceItem {
                unit: unit.into(),
                load: String::new(),
                active: String::new(),
                sub: String::new(),
                description: String::new(),
                is_enabled: false,
                unit_file_state: if load == "masked" {
                    "masked"
                } else {
                    "unknown"
                }
                .into(),
            });
            service.load = load.into();
            service.active = active.into();
            service.sub = sub.into();
            service.description = parts.collect::<Vec<_>>().join(" ");
        }

        let mut services: Vec<_> = units.into_values().collect();
        services.sort_by(|a, b| {
            let rank = |s: &ServiceItem| if s.active == "active" { 0 } else { 1 };
            rank(a).cmp(&rank(b)).then_with(|| a.unit.cmp(&b.unit))
        });

        services
    }

    fn list_with(
        read: impl Fn(&[&str]) -> Result<String, String>,
    ) -> Result<Vec<ServiceItem>, String> {
        let files = read(&[
            "list-unit-files",
            "--type=service",
            "--full",
            "--no-pager",
            "--no-legend",
        ])?;
        let runtime = read(&[
            "list-units",
            "--type=service",
            "--all",
            "--full",
            "--no-pager",
            "--no-legend",
        ])?;
        let services = Self::parse_unit_lines(Some(&runtime), &files);
        if services.is_empty() && (!files.trim().is_empty() || !runtime.trim().is_empty()) {
            return Err("Could not recognize the service list returned by systemctl.".into());
        }
        Ok(services)
    }

    pub fn list_services() -> Result<Vec<ServiceItem>, String> {
        let systemctl = crate::util::find_program("systemctl")
            .ok_or_else(|| "systemctl is unavailable on this system.".to_string())?;
        Self::list_with(|args| {
            let output = crate::util::run_program(&systemctl, args)
                .map_err(|error| format!("Could not run systemctl {}: {error}", args[0]))?;
            if !output.status.success() {
                let detail = String::from_utf8_lossy(&output.stderr);
                return Err(format!(
                    "systemctl {} failed ({}). {}",
                    args[0],
                    output.status,
                    detail.trim()
                ));
            }
            Ok(String::from_utf8_lossy(&output.stdout).into_owned())
        })
    }

    pub fn toggle_service(unit_name: &str, action: &str) -> Result<String, String> {
        let valid_actions = ["start", "stop", "restart", "enable", "disable"];
        if !valid_actions.contains(&action) {
            return Err("Invalid systemctl action".to_string());
        }
        let systemctl = crate::util::find_program("systemctl")
            .ok_or_else(|| "systemctl is unavailable on this system.".to_string())?;

        // A runtime enablement must be removed from /run, not from /etc.
        let mut args = vec![action];
        if matches!(action, "enable" | "disable") {
            let state = crate::util::run_program(&systemctl, &["is-enabled", "--", unit_name])
                .map_err(|e| e.to_string())?;
            // `is-enabled` also prints the state on nonzero exits (e.g. disabled).
            match (action, String::from_utf8_lossy(&state.stdout).trim()) {
                ("disable", "enabled-runtime") => args.push("--runtime"),
                ("disable", "enabled") | ("enable", "disabled") => {}
                _ => {
                    return Err(format!(
                        "Cannot {action} {unit_name} in its current state. Refresh Services."
                    ))
                }
            }
        }
        args.extend(["--", unit_name]);
        let output = crate::util::run_program(&systemctl, &args).map_err(|e| e.to_string())?;

        if output.status.success() {
            return Ok(format!(
                "Successfully performed {} on {}",
                action, unit_name
            ));
        }

        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let needs_auth = stderr.contains("Interactive authentication required")
            || stderr.contains("Access denied")
            || stderr.contains("permission");

        if needs_auth {
            let pkexec = crate::util::find_program("pkexec")
                .ok_or_else(|| "pkexec is unavailable on this system.".to_string())?;
            let elevated = Command::new(pkexec)
                .arg(&systemctl)
                .args(&args)
                .env("LC_ALL", "C")
                .env("LANG", "C")
                .output()
                .map_err(|e| format!("Failed to request administrator permission: {}", e))?;
            if elevated.status.success() {
                return Ok(format!(
                    "Successfully performed {} on {}",
                    action, unit_name
                ));
            }
            let elevated_err = String::from_utf8_lossy(&elevated.stderr).trim().to_string();
            return Err(if elevated_err.is_empty() {
                format!(
                    "Failed to {} {} (permission denied or cancelled)",
                    action, unit_name
                )
            } else {
                elevated_err
            });
        }

        Err(if stderr.is_empty() {
            format!("Failed to {} {}", action, unit_name)
        } else {
            stderr
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_from_either_systemctl_query_reach_the_caller() {
        for failed in ["list-unit-files", "list-units"] {
            let result = ServiceManager::list_with(|args| {
                if args[0] == failed {
                    Err("Failed to connect to bus".into())
                } else {
                    Ok("demo.service enabled enabled".into())
                }
            });
            assert!(result.unwrap_err().contains("Failed to connect to bus"));
        }
        assert!(ServiceManager::list_with(|_| Ok("unrecognized output".into())).is_err());
        assert!(ServiceManager::list_with(|_| Ok(String::new()))
            .unwrap()
            .is_empty());
    }

    #[test]
    fn parses_active_and_failed_systemd_unit_prefixes() {
        let sample = "  sshd.service loaded active running OpenSSH Daemon\n\
● legacy.service loaded failed failed Legacy Service\n\
× broken.service loaded failed failed Broken Service\n";
        let units = ServiceManager::parse_unit_lines(Some(sample), "sshd.service enabled disabled");
        assert_eq!(units.len(), 3);
        assert_eq!(units[0].unit, "sshd.service");
        assert!(units[0].is_enabled);
        assert_eq!(units[1].unit, "broken.service");
        assert_eq!(units[1].active, "failed");
        assert_eq!(units[1].description, "Broken Service");
        assert_eq!(units[2].unit, "legacy.service");
        assert_eq!(units[2].active, "failed");
        assert_eq!(units[2].unit_file_state, "unknown");
    }

    #[test]
    fn combines_runtime_units_and_installed_files_without_losing_states() {
        let files = "a.service static -\nb.service masked enabled\nc.service enabled-runtime disabled\n\
                     d.service disabled enabled\ntemplate@.service indirect -\nother.timer enabled -";
        let runtime = "c.service loaded active running Current service\n\
                       a.service loaded inactive dead Static service\n\
                       transient.service loaded active running Runtime only";
        let rows = ServiceManager::parse_unit_lines(Some(runtime), files);
        let states: Vec<_> = rows
            .iter()
            .map(|s| (s.unit.as_str(), s.unit_file_state.as_str()))
            .collect();
        assert_eq!(
            states,
            [
                ("c.service", "enabled-runtime"),
                ("transient.service", "unknown"),
                ("a.service", "static"),
                ("b.service", "masked"),
                ("d.service", "disabled"),
                ("template@.service", "indirect"),
            ]
        );
        assert!(rows[0].is_enabled);
        assert_eq!(rows[4].active, "inactive");
        assert_eq!(rows[4].load, "not-loaded");
        assert_eq!(
            ServiceManager::parse_unit_lines(None, files)[0].active,
            "unknown"
        );
    }
}
