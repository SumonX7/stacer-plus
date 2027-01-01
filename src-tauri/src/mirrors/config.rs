//! Zypper's FILES section supports editing standalone .repo definitions. Only
//! replace one canonical Packman baseurl, leaving all other bytes untouched.
use super::PACKMAN;
use stacer_plus_shared::mirrors::PackmanSettings;
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

const LIVE: &str = "Packman.repo";
const BACKUP: &str = "Packman.repo.stacer-plus-backup";
pub(super) const LIMIT: usize = 65536;
const UNSUPPORTED: &str = "Requires an enabled, standalone Packman.repo with one trusted Slowroll HTTPS URL and signature checks enabled.";
const CONFLICT: &str =
    "Packman settings differ from the saved copy. Check Packman.repo before changing mirrors.";

#[derive(PartialEq, Eq, serde::Serialize)]
pub(super) struct Snapshot {
    live: String,
    backup: Option<String>,
    pub(super) settings: PackmanSettings,
}

fn fields<'a>(text: &'a str, header: &str) -> Option<HashMap<&'a str, &'a str>> {
    if text.contains('\0')
        || text
            .lines()
            .any(|line| line.contains('\r') || line.trim_end().ends_with('\\'))
    {
        return None;
    }
    let mut lines = text
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('#'));
    if lines.next()? != header {
        return None;
    }
    let mut values = HashMap::new();
    for line in lines {
        let (key, value) = line.split_once('=')?;
        let key = key.trim();
        if key.is_empty()
            || !key.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
            || values.insert(key, value.trim()).is_some()
        {
            return None;
        }
    }
    matches!(values.get("enabled"), Some(&"1" | &"true")).then_some(values)
}

pub(super) fn slowroll(text: &str) -> bool {
    let Some(values) = fields(text, "[openSUSE:repo-oss]") else {
        return false;
    };
    matches!(
        values
            .get("baseurl")
            .map(|v| v.strip_suffix('/').unwrap_or(v)),
        Some(
            "http://download.opensuse.org/slowroll/repo/oss"
                | "https://download.opensuse.org/slowroll/repo/oss"
        )
    ) && values.get("service") == Some(&"openSUSE")
        && !values.contains_key("mirrorlist")
        && !values.contains_key("metalink")
        && ["gpgcheck", "repo_gpgcheck", "pkg_gpgcheck"]
            .iter()
            .all(|key| matches!(values.get(key), None | Some(&"true" | &"1")))
}

fn packman(text: &str) -> Result<&str, &'static str> {
    let values = fields(text, "[Packman]").ok_or(UNSUPPORTED)?;
    for (&key, &value) in &values {
        match key {
            "enabled" | "name" | "autorefresh" | "priority" | "keeppackages" | "gpgkey" => (),
            "type" if value == "rpm-md" => (),
            "baseurl" if PACKMAN.contains(&value) => (),
            "gpgcheck" | "repo_gpgcheck" | "pkg_gpgcheck" if matches!(value, "1" | "true") => (),
            "service" => {
                return Err("A service manages Packman. Its mirror cannot be changed here.")
            }
            _ => return Err(UNSUPPORTED),
        }
    }
    values.get("baseurl").copied().ok_or(UNSUPPORTED)
}

fn rewritten(text: &str, target: &str) -> Result<String, &'static str> {
    let url = packman(text)?;
    if !PACKMAN.contains(&target) || target == url {
        return Err(CONFLICT);
    }
    // The parser returns a slice of the original baseurl line. A name or
    // comment can contain identical bytes, and CRLF must survive unchanged.
    let start = url.as_ptr() as usize - text.as_ptr() as usize;
    let mut output = text.to_owned();
    output.replace_range(start..start + url.len(), target);
    Ok(output)
}

fn read(path: &Path) -> io::Result<String> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.nlink() != 1
        || meta.len() > LIMIT as u64
        || meta.mode() & 0o7777 != 0o644
        || (nix::unistd::Uid::effective().is_root() && (meta.uid() != 0 || meta.gid() != 0))
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut text = String::new();
    file.take(LIMIT as u64 + 1).read_to_string(&mut text)?;
    if text.len() as u64 != meta.len() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(text)
}

pub(super) fn oss_enabled(dir: &Path) -> bool {
    read(&dir.join("openSUSE:repo-oss.repo")).is_ok_and(|text| slowroll(&text))
}

pub(super) fn snapshot(dir: &Path) -> Result<Snapshot, &'static str> {
    let live = read(&dir.join(LIVE)).map_err(|_| UNSUPPORTED)?;
    let current = packman(&live)?.to_owned();
    let (backup, previous) = match read(&dir.join(BACKUP)) {
        Ok(saved) => {
            let (target, original) = saved.split_once('\n').ok_or(CONFLICT)?;
            let applied = rewritten(original, target)?;
            let previous = if live == applied {
                Some(packman(original)?.to_owned())
            } else if live == original {
                // Interrupted apply or completed restore. Keep the backup in
                // the review, but there is no change to undo.
                None
            } else {
                return Err(CONFLICT);
            };
            (Some(saved), previous)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => (None, None),
        Err(_) => return Err(CONFLICT),
    };
    Ok(Snapshot {
        live,
        backup,
        settings: PackmanSettings { current, previous },
    })
}

fn stage(dir: &Path, contents: &str) -> io::Result<tempfile::NamedTempFile> {
    let mut file = tempfile::Builder::new()
        .prefix(".stacer-plus-Packman-")
        .tempfile_in(dir)?;
    file.write_all(contents.as_bytes())?;
    file.as_file()
        .set_permissions(fs::Permissions::from_mode(0o644))?;
    file.as_file().sync_all()?;
    Ok(file)
}

pub(super) fn change(
    dir: &Path,
    from: &str,
    to: &str,
    restore: bool,
    expected: &Snapshot,
) -> Result<(), &'static str> {
    if snapshot(dir)? != *expected {
        return Err(CONFLICT);
    }
    let text = &expected.live;
    let state = &expected.settings;
    if state.current != from || state.previous.as_deref() != restore.then_some(to) {
        return Err(CONFLICT);
    }
    let updated = rewritten(text, to)?;
    if !restore && to.len() + 1 + text.len() > LIMIT {
        return Err("The saved Packman setting would exceed the safe file limit.");
    }
    let live = dir.join(LIVE);
    let backup = dir.join(BACKUP);
    let commit = || -> io::Result<()> {
        let folder = File::open(dir)?;
        folder.try_lock()?;
        let temp = stage(dir, &updated)?;
        let contents = format!("{to}\n{text}");
        let saved = if !restore {
            Some(stage(dir, &contents)?)
        } else {
            None
        };
        if snapshot(dir).as_ref() != Ok(expected) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if let Some(saved) = saved {
            if expected.backup.is_some() {
                // Only a reviewed, redundant backup can be replaced here.
                saved.persist(&backup)?;
            } else {
                saved.persist_noclobber(&backup)?;
            }
            folder.sync_all()?;
            if read(&live)? != *text || read(&backup)? != contents {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        temp.persist(&live)?;
        folder.sync_all()?;
        if restore {
            if read(&live)? != updated
                || read(&backup)? != *expected.backup.as_ref().ok_or(io::ErrorKind::InvalidData)?
            {
                return Err(io::ErrorKind::InvalidData.into());
            }
            fs::remove_file(backup)?;
            folder.sync_all()?;
        }
        Ok(())
    };
    commit().map_err(|_| "Could not finish the Packman change. Check its settings and try again.")
}
