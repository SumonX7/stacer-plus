use stacer_plus_shared::ServiceItem;
use std::collections::HashMap;
use std::process::Command;

pub struct ServiceManager;

impl ServiceManager {
    fn enabled_states() -> HashMap<String, bool> {
        let mut states = HashMap::new();
        let Some(systemctl) = crate::util::find_program("systemctl") else {
            return states;
        };
        let output = crate::util::run_program(
            &systemctl,
            &["list-unit-files", "--type=service", "--no-pager", "--no-legend"],
        );
        if let Ok(out) = output {
            let text = String::from_utf8_lossy(&out.stdout);
            for line in text.lines() {
                let mut parts = line.split_whitespace();
                if let (Some(unit), Some(state)) = (parts.next(), parts.next()) {
                    let enabled = state == "enabled";
                    states.insert(unit.to_string(), enabled);
                }
            }
        }
        states
    }

    pub fn parse_unit_lines(text: &str, enabled: &HashMap<String, bool>) -> Vec<ServiceItem> {
        let mut services = Vec::new();
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }

            // Strip leading status glyph (systemd uses "●", and "×" for failed units).
            let clean_line = trimmed
                .trim_start_matches(['●', '×', '*'])
                .trim();

            let parts: Vec<&str> = clean_line.split_whitespace().collect();
            if parts.len() >= 4 {
                let unit = parts[0].to_string();
                let load = parts[1].to_string();
                let active = parts[2].to_string();
                let sub = parts[3].to_string();
                let description = if parts.len() > 4 {
                    parts[4..].join(" ")
                } else {
                    String::new()
                };

                let is_enabled = enabled.get(&unit).copied().unwrap_or(false);

                services.push(ServiceItem {
                    unit,
                    load,
                    active,
                    sub,
                    description,
                    is_enabled,
                });
            }
        }
        services
    }

    pub fn list_services() -> Vec<ServiceItem> {
        let enabled = Self::enabled_states();
        let Some(systemctl) = crate::util::find_program("systemctl") else {
            return Vec::new();
        };
        let output = crate::util::run_program(
            &systemctl,
            &["list-units", "--type=service", "--all", "--no-pager", "--no-legend"],
        );

        let mut services = if let Ok(out) = output {
            let text = String::from_utf8_lossy(&out.stdout);
            Self::parse_unit_lines(&text, &enabled)
        } else {
            Vec::new()
        };

        services.sort_by(|a, b| {
            let rank = |s: &ServiceItem| if s.active == "active" { 0 } else { 1 };
            rank(a).cmp(&rank(b)).then_with(|| a.unit.cmp(&b.unit))
        });

        services
    }

    pub fn toggle_service(unit_name: &str, action: &str) -> Result<String, String> {
        let valid_actions = ["start", "stop", "restart", "enable", "disable"];
        if !valid_actions.contains(&action) {
            return Err("Invalid systemctl action".to_string());
        }
        let systemctl = crate::util::find_program("systemctl")
            .ok_or_else(|| "systemctl is unavailable on this system.".to_string())?;

        let output = crate::util::run_program(&systemctl, &[action, "--", unit_name])
            .map_err(|e| e.to_string())?;

        if output.status.success() {
            return Ok(format!("Successfully performed {} on {}", action, unit_name));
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
                .args([action, "--", unit_name])
                .env("LC_ALL", "C")
                .env("LANG", "C")
                .output()
                .map_err(|e| format!("Failed to request administrator permission: {}", e))?;
            if elevated.status.success() {
                return Ok(format!("Successfully performed {} on {}", action, unit_name));
            }
            let elevated_err = String::from_utf8_lossy(&elevated.stderr).trim().to_string();
            return Err(if elevated_err.is_empty() {
                format!("Failed to {} {} (permission denied or cancelled)", action, unit_name)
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
    fn parses_active_and_failed_systemd_unit_prefixes() {
        let mut enabled = HashMap::new();
        enabled.insert("sshd.service".to_string(), true);
        let sample = "  sshd.service loaded active running OpenSSH Daemon\n\
● legacy.service loaded failed failed Legacy Service\n\
× broken.service loaded failed failed Broken Service\n";
        let units = ServiceManager::parse_unit_lines(sample, &enabled);
        assert_eq!(units.len(), 3);
        assert_eq!(units[0].unit, "sshd.service");
        assert!(units[0].is_enabled);
        assert_eq!(units[1].unit, "legacy.service");
        assert_eq!(units[1].active, "failed");
        assert_eq!(units[2].unit, "broken.service");
        assert_eq!(units[2].active, "failed");
        assert_eq!(units[2].description, "Broken Service");
    }
}
