//! Read only the primary metadata selected by the local repository index.
//! The expanded Slowroll index can exceed a gigabyte, so stream one record at a time.
use std::collections::HashMap;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use quick_xml::{events::Event, Reader};
use stacer_plus_shared::{PackageSource, UpdateItem};

pub(crate) fn populate_sizes(root: &Path, items: &mut [UpdateItem]) {
    let mut groups = HashMap::<String, HashMap<String, usize>>::new();
    for (idx, item) in items.iter().enumerate() {
        if item.source != PackageSource::Rpm || item.kind.as_deref() != Some("package") {
            continue;
        }
        let (Some(repo), Some(arch), Some(version)) =
            (&item.repository, &item.arch, &item.available_version)
        else {
            continue;
        };
        if crate::util::is_safe_token(repo, 200, true) {
            let edition = version.strip_prefix("0:").unwrap_or(version);
            groups
                .entry(repo.clone())
                .or_default()
                .insert(format!("{}:{arch}:{edition}", item.name), idx);
        }
    }
    for (repo, wanted) in groups {
        if let Some(path) = primary_file(&root.join(repo).join("repodata")) {
            for (idx, bytes) in read_sizes(&path, &wanted).unwrap_or_default() {
                items[idx].size_bytes = Some(bytes);
            }
        }
    }
}

fn primary_file(dir: &Path) -> Option<PathBuf> {
    let xml = std::fs::read_to_string(dir.join("repomd.xml")).ok()?;
    let doc = roxmltree::Document::parse(&xml).ok()?;
    let entry = doc
        .descendants()
        .find(|n| n.has_tag_name("data") && n.attribute("type") == Some("primary"))?;
    let file = entry
        .children()
        .find(|n| n.has_tag_name("location"))?
        .attribute("href")?
        .strip_prefix("repodata/")?;
    if !crate::util::is_safe_token(file, 255, false) {
        return None;
    }
    let path = dir.join(file);
    path.symlink_metadata().ok()?.is_file().then_some(path)
}

fn read_sizes(path: &Path, wanted: &HashMap<String, usize>) -> Option<Vec<(usize, u64)>> {
    let tool = match path.extension()?.to_str()? {
        "xml" => return parse_primary(std::fs::File::open(path).ok()?, wanted),
        "gz" => "/usr/bin/gzip",
        "zst" => "/usr/bin/zstd",
        "xz" => "/usr/bin/xz",
        "bz2" => "/usr/bin/bzip2",
        _ => return None,
    };
    let mut child = Command::new(tool)
        .args(["-dc", "--"])
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let result = child
        .stdout
        .take()
        .and_then(|out| parse_primary(out, wanted));
    if result.is_none() {
        let _ = child.kill();
    }
    if child.wait().ok()?.success() {
        result
    } else {
        None
    }
}

fn parse_primary(input: impl Read, wanted: &HashMap<String, usize>) -> Option<Vec<(usize, u64)>> {
    let mut xml = Reader::from_reader(BufReader::with_capacity(128 * 1024, input));
    let mut buf = Vec::new();
    let mut result = Vec::new();
    let (mut name, mut arch, mut edition) = (String::new(), String::new(), String::new());
    let mut depth = 0usize;
    loop {
        buf.clear();
        match xml.read_event_into(&mut buf).ok()? {
            Event::Start(tag) if depth == 2 && matches!(tag.name().0, "name" | "arch") => {
                let text = xml
                    .read_text_into(tag.name(), &mut Vec::new())
                    .ok()?
                    .to_string();
                if tag.name().0 == "name" {
                    name = text;
                } else {
                    arch = text;
                }
            }
            Event::Empty(tag) if depth == 2 => {
                let attr = |key| {
                    tag.try_get_attribute(key)
                        .ok()
                        .flatten()
                        .map(|a| a.value.into_owned())
                };
                match tag.name().0 {
                    "version" => {
                        let epoch = attr("epoch")
                            .filter(|v| v != "0" && !v.is_empty())
                            .map(|v| format!("{v}:"))
                            .unwrap_or_default();
                        edition = format!("{epoch}{}-{}", attr("ver")?, attr("rel")?);
                    }
                    "size" => {
                        if let Some(&idx) = wanted.get(&format!("{name}:{arch}:{edition}")) {
                            if let Some(bytes) = attr("package").and_then(|s| s.parse().ok()) {
                                result.push((idx, bytes));
                            }
                        }
                    }
                    _ => {}
                }
            }
            Event::Start(tag) => {
                if depth == 1 && tag.name().0 == "package" {
                    name.clear();
                    arch.clear();
                    edition.clear();
                }
                depth += 1;
            }
            Event::End(_) => depth = depth.checked_sub(1)?,
            Event::Eof => return (depth == 0).then_some(result),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_only_exact_repository_edition_arch_and_package_bytes() {
        let mut updates = crate::packages::parse_zypper_updates_xml(
            r#"<stream><update-status><update-list>
            <update name="demo" arch="x86_64" edition="0:2-1"><source alias="test:oss"/></update>
            <update name="demo" arch="noarch" edition="2-1"><source alias="test:oss"/></update>
            <update name="demo" arch="x86_64" edition="1:2-1"><source alias="test:oss"/></update>
            <update name="demo" arch="x86_64" edition="2-1"><source alias="../other"/></update>
            </update-list></update-status></stream>"#,
        )
        .unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("test:oss/repodata");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(repo.join("repomd.xml"), r#"<repomd><data type="primary"><location href="repodata/test-primary.xml"/></data></repomd>"#).unwrap();
        std::fs::write(repo.join("test-primary.xml"), r#"<metadata>
            <package type="rpm"><name>demo</name><arch>x86_64</arch><version epoch="0" ver="2" rel="1"/><size installed="900" package="323"/></package>
            <package type="rpm"><name>demo</name><arch>x86_64</arch><version epoch="0" ver="2" rel="2"/><size package="101"/></package></metadata>"#).unwrap();
        populate_sizes(tmp.path(), &mut updates);
        assert_eq!(
            updates.iter().map(|x| x.size_bytes).collect::<Vec<_>>(),
            [Some(323), None, None, None]
        );
    }

    #[test]
    #[ignore = "requires a local Zypper metadata cache and pending RPM updates"]
    fn compare_local_cached_downloads() {
        let output = crate::util::run_program(
            Path::new("/usr/bin/zypper"),
            &[
                "--xmlout",
                "--no-refresh",
                "--non-interactive",
                "list-updates",
            ],
        )
        .unwrap();
        let mut updates =
            crate::packages::parse_zypper_updates_xml(&String::from_utf8(output.stdout).unwrap())
                .unwrap();
        populate_sizes(Path::new("/var/cache/zypp/raw"), &mut updates);
        let total: Option<u64> = updates.iter().map(|u| u.size_bytes).sum();
        println!(
            "Matched {} cached RPMs, {} bytes",
            updates.len(),
            total.unwrap()
        );
        assert!(!updates.is_empty());
    }
}
