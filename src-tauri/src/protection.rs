use stacer_plus_shared::PackageSource;

const CORE_RPM_PACKAGES: &[&str] = &[
    "glibc",
    "glibc-locale-base",
    "systemd",
    "bash",
    "coreutils",
    "filesystem",
    "rpm",
    "libzypp",
    "zypper",
    "openSUSE-release",
    "openSUSE-Tumbleweed-release",
    "patterns-base-minimal_base",
    "patterns-base-base",
    "patterns-gnome-GNOME",
    "gnome-shell",
    "gnome-session",
    "gdm",
    "mutter",
    "xorg-x11-server-Xwayland",
    "polkit",
    "dbus-1",
    "NetworkManager",
    "sudo",
    "util-linux",
    "pam",
    "shadow",
    "snapd",
];

const CORE_SNAP_PACKAGES: &[&str] = &["snapd", "bare"];

/// Returns the reason an RPM package is too important to uninstall from Stacer Plus.
pub fn rpm_protection(name: &str) -> Option<&'static str> {
    if name == "kernel-default" || name.starts_with("kernel-default-") {
        return Some("Kernel packages are required to boot openSUSE Tumbleweed.");
    }
    if name == "kernel-firmware" || name.starts_with("kernel-firmware-") {
        return Some("Kernel firmware is required for hardware to work correctly.");
    }
    if name.starts_with("grub2") || name == "shim" {
        return Some("The bootloader is required for the system to start.");
    }
    if CORE_RPM_PACKAGES.contains(&name) {
        return Some("This package is part of the core openSUSE Tumbleweed system or GNOME session.");
    }
    None
}

fn is_snap_runtime(name: &str) -> bool {
    if matches!(name, "core" | "base") {
        return true;
    }
    for prefix in ["core", "base"] {
        if let Some(rest) = name.strip_prefix(prefix) {
            let digits = rest.strip_prefix('-').unwrap_or(rest);
            if !digits.is_empty() && digits.chars().all(|ch| ch.is_ascii_digit()) {
                return true;
            }
        }
    }
    if let Some(rest) = name.strip_prefix("gnome-") {
        return rest.starts_with(|ch: char| ch.is_ascii_digit())
            && rest
                .chars()
                .all(|ch| ch.is_ascii_digit() || ch == '-');
    }
    false
}

pub fn snap_protection(name: &str) -> Option<&'static str> {
    if CORE_SNAP_PACKAGES.contains(&name) {
        return Some("This snap is part of the Snap runtime and cannot be removed safely.");
    }
    if is_snap_runtime(name) {
        return Some("Runtime and base snaps are required by other installed snaps.");
    }
    None
}

pub fn validate_package_name(source: PackageSource, name: &str) -> bool {
    if !crate::util::is_safe_token(name, 200, false) {
        return false;
    }
    match source {
        PackageSource::Rpm => {
            let mut chars = name.chars();
            match chars.next() {
                Some(first) if first.is_ascii_alphanumeric() => {}
                _ => return false,
            }
            chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '.' | '_' | '-'))
        }
        PackageSource::Flatpak => {
            // Flatpak application IDs are reverse-DNS-like, e.g. org.mozilla.firefox.
            name.contains('.')
                && name
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
        }
        PackageSource::Snap => {
            name.chars()
                .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-')
        }
    }
}

pub fn validate_installation(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protects_system_critical_rpm_packages() {
        assert!(rpm_protection("systemd").is_some());
        assert!(rpm_protection("kernel-default").is_some());
        assert!(rpm_protection("kernel-default-extra").is_some());
        assert!(rpm_protection("grub2-x86_64-efi").is_some());
        assert!(rpm_protection("gnome-shell").is_some());
        assert!(rpm_protection("firefox").is_none());
        assert!(rpm_protection("gimp").is_none());
        assert!(rpm_protection("libreoffice-writer").is_none());
    }

    #[test]
    fn protects_snap_runtimes_but_not_apps() {
        assert!(snap_protection("snapd").is_some());
        assert!(snap_protection("core22").is_some());
        assert!(snap_protection("base-24").is_some());
        assert!(snap_protection("gnome-46-2404").is_some());
        assert!(snap_protection("firefox").is_none());
        assert!(snap_protection("code").is_none());
    }

    #[test]
    fn rejects_option_like_and_malformed_names() {
        assert!(validate_package_name(PackageSource::Rpm, "libstdc++6"));
        assert!(validate_package_name(PackageSource::Rpm, "python311-pip"));
        assert!(!validate_package_name(PackageSource::Rpm, "--clean-deps"));
        assert!(!validate_package_name(PackageSource::Rpm, "firefox;rm"));
        assert!(!validate_package_name(PackageSource::Rpm, "a b"));

        assert!(validate_package_name(
            PackageSource::Flatpak,
            "org.mozilla.firefox"
        ));
        assert!(!validate_package_name(PackageSource::Flatpak, "firefox"));

        assert!(validate_package_name(PackageSource::Snap, "code"));
        assert!(!validate_package_name(PackageSource::Snap, "Code"));
        assert!(!validate_package_name(PackageSource::Snap, "a b"));
    }
}
