use super::*;
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};

const NOW: u64 = 1_800_000_000;
const INDEX: &str = r#"<repomd xmlns="http://linux.duke.edu/metadata/repo"><revision>1799999900</revision><data type="primary"><timestamp>1799999930</timestamp><size>660965</size><location href="repodata/primary.xml.gz"/></data></repomd>"#;

#[test]
fn checks_the_branch_and_age_before_fetching_any_sample() {
    let index = probe::primary(INDEX, Source::Packman, NOW).unwrap();
    assert_eq!(index.href, "repodata/primary.xml.gz");
    assert_eq!(index.timestamp, NOW - 70);
    assert!(probe::primary(INDEX, Source::Oss, NOW).is_err());
    assert!(probe::primary(INDEX, Source::Packman, NOW + 15 * 86400).is_err());
    assert!(probe::primary(INDEX, Source::Packman, NOW - 86400).is_err());
    for path in [
        "https://example.org",
        "repodata/../primary.xml.gz",
        "repodata/a?b",
        "repodata/%2e%2e/primary.xml.gz",
        "repodata/{a,b}-primary.xml.gz",
        "repodata/filelists.xml.gz",
    ] {
        assert!(probe::primary(
            &INDEX.replace("repodata/primary.xml.gz", path),
            Source::Packman,
            NOW
        )
        .is_err());
    }
    let oss = INDEX.replace(
        "primary.xml.gz",
        &format!("{}-primary.xml.zst", "a".repeat(128)),
    );
    assert!(probe::primary(&oss, Source::Oss, NOW + 31 * 86400).is_ok());
    assert!(probe::primary(&oss, Source::Oss, NOW + 65 * 86400).is_err());
}

fn sample() -> Vec<u8> {
    let mut data = vec![0; 262144];
    data[..3].copy_from_slice(b"\x1f\x8b\x08");
    data.extend_from_slice(b"\n206 0.123456 250000 bytes 0-262143/660965");
    data
}

#[test]
fn only_complete_range_responses_count_towards_the_ranking() {
    let index = probe::primary(INDEX, Source::Packman, NOW).unwrap();
    let speed = probe::measure(&sample(), &index).unwrap();
    assert_eq!((speed.latency_ms, speed.bytes_per_second), (123, 250000));
    let mut data = sample();
    data[262145] = b'3';
    assert!(probe::measure(&data, &index).is_err());
    assert!(probe::measure(b"<html>blocked</html>", &index).is_err());
    let mut data = sample();
    data[0] = b'<';
    assert!(probe::measure(&data, &index).is_err());
    for trailer in [
        "206 NaN 250000 bytes 0-262143/660965",
        "206 0.1 -1 bytes 0-262143/660965",
        "206 0.1 250000 bytes 0-262143/660966",
        "206 0.1 250000 bytes 0-1-262143/660965",
    ] {
        let mut data = sample();
        data.truncate(262145);
        data.extend_from_slice(trailer.as_bytes());
        assert!(probe::measure(&data, &index).is_err());
    }
}

#[test]
fn different_metadata_is_rejected_even_with_the_same_timestamp() {
    let mut urls = Vec::new();
    let rows = probe::benchmark(Source::Packman, NOW, |url, range| {
        urls.push(url.to_owned());
        if range {
            let mut bytes = sample();
            if url.starts_with(FAU) {
                bytes[262158] = b'7';
            }
            Ok(bytes)
        } else if url.starts_with(GWDG) || url.starts_with(FAU) {
            Ok(INDEX.as_bytes().to_vec())
        } else {
            Ok(INDEX.replace("1799999900", "1799999899").into_bytes())
        }
    });
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].url, FAU);
    assert_eq!(rows[0].result.as_ref().unwrap().metadata_seconds, 70);
    assert!(rows[2].result.is_err());
    assert_eq!(
        urls.iter()
            .filter(|u| u.ends_with("primary.xml.gz"))
            .count(),
        2
    );
    assert!(urls
        .iter()
        .all(|u| u.starts_with("https://")
            && u.contains("/packman/suse/openSUSE_Slowroll/repodata/")));
}

const ORIGINAL: &str = "# keep this\n[Packman]\nenabled=1\nautorefresh=1\npriority=90\ngpgcheck=1\nbaseurl=https://ftp.gwdg.de/pub/linux/misc/packman/suse/openSUSE_Slowroll/\n";
const GWDG: &str = "https://ftp.gwdg.de/pub/linux/misc/packman/suse/openSUSE_Slowroll/";
const FAU: &str = "https://ftp.fau.de/packman/suse/openSUSE_Slowroll/";

fn fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let live = dir.path().join("Packman.repo");
    fs::write(&live, ORIGINAL).unwrap();
    fs::set_permissions(&live, fs::Permissions::from_mode(0o644)).unwrap();
    dir
}

fn edit(dir: &Path, from: &str, to: &str, restore: bool) -> Result<(), &'static str> {
    let expected = config::snapshot(dir)?;
    config::change(dir, from, to, restore, &expected)
}

#[test]
fn no_fallback_to_a_candidate_when_the_reference_index_fails() {
    for source in [Source::Oss, Source::Packman] {
        let mut calls = Vec::new();
        let rows = probe::benchmark(source, NOW, |url, range| {
            calls.push((url.to_owned(), range));
            Err("offline".into())
        });
        assert_eq!(
            calls,
            [(
                format!("{}repodata/repomd.xml", probe::source_root(source)),
                false
            )]
        );
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|row| row.result.is_err()));
    }
}

#[test]
fn redirects_and_partial_index_responses_are_never_used() {
    for code in ["206", "301", "307", "404"] {
        assert!(probe::index_body(format!("{INDEX}\n{code}").into_bytes()).is_err());
    }
    assert_eq!(
        probe::index_body(format!("{INDEX}\n200").into_bytes()).unwrap(),
        INDEX.as_bytes()
    );
}

#[test]
fn duplicate_or_foreign_index_fields_are_ambiguous() {
    for text in [
        INDEX.replace("<revision>", "<revision>12</revision><revision>"),
        INDEX.replace("<size>", "<size xmlns='urn:wrong'>"),
        INDEX.replace("<timestamp>", "<timestamp>1</timestamp><timestamp>"),
        INDEX.replace("<location ", "<location href='bad'/><location "),
    ] {
        assert!(probe::primary(&text, Source::Packman, NOW).is_err());
    }
}

#[test]
fn a_url_in_a_comment_is_never_rewritten() {
    let temp = fixture();
    let dir = temp.path();
    let live = dir.join("Packman.repo");
    let text = format!(
        "# {GWDG}\r\n{}",
        ORIGINAL
            .replace("baseurl=", "baseurl =  ")
            .replace('\n', "\r\n")
    );
    fs::write(&live, &text).unwrap();
    edit(dir, GWDG, FAU, false).unwrap();
    assert_eq!(
        fs::read_to_string(&live).unwrap(),
        text.replace(&format!("  {GWDG}"), &format!("  {FAU}"))
    );
    edit(dir, FAU, GWDG, true).unwrap();
    assert_eq!(fs::read_to_string(&live).unwrap(), text);
}

#[test]
fn only_an_enabled_matching_slowroll_source_is_probed() {
    let repo = "[openSUSE:repo-oss]\nname=repo-oss\nenabled=1\nbaseurl=http://download.opensuse.org/slowroll/repo/oss\nservice=openSUSE\n";
    assert!(config::slowroll(repo));
    assert!(!config::slowroll(&repo.replace("slowroll", "tumbleweed")));
    assert!(!config::slowroll(&repo.replace("enabled=1", "enabled=0")));
    assert!(!config::slowroll(&repo.replace(".org/", ".org.example/")));
}

#[test]
fn replacing_a_mirror_preserves_comments_containing_the_same_url() {
    let temp = fixture();
    let live = temp.path().join("Packman.repo");
    std::fs::write(&live, format!("# {GWDG}\n{ORIGINAL}")).unwrap();
    edit(temp.path(), GWDG, FAU, false).unwrap();
    assert_eq!(
        std::fs::read_to_string(live).unwrap(),
        format!("# {GWDG}\n{}", ORIGINAL.replace(GWDG, FAU))
    );
}

#[test]
fn apply_preserves_signing_and_restore_survives_a_new_read() {
    let temp = fixture();
    let dir = temp.path();
    let live = dir.join("Packman.repo");
    edit(dir, GWDG, FAU, false).unwrap();
    assert_eq!(
        fs::read_to_string(&live).unwrap(),
        ORIGINAL.replace(GWDG, FAU)
    );
    let status = config::snapshot(dir).unwrap().settings;
    assert_eq!(status.current, FAU);
    assert_eq!(status.previous.as_deref(), Some(GWDG));
    assert!(edit(dir, FAU, GWDG, false).is_err());
    edit(dir, FAU, GWDG, true).unwrap();
    assert_eq!(fs::read_to_string(live).unwrap(), ORIGINAL);
    assert_eq!(config::snapshot(dir).unwrap().settings.previous, None);
}

#[test]
fn service_managed_ambiguous_and_untrusted_packman_entries_are_untouched() {
    let temp = fixture();
    let dir = temp.path();
    let live = dir.join("Packman.repo");
    for text in [
        format!("{ORIGINAL}service=openSUSE\n"),
        format!("{ORIGINAL}baseurl={FAU}\n"),
        format!("{ORIGINAL}mirrorlist=https://example.org\n"),
        format!("{ORIGINAL}[other]\n"),
        ORIGINAL.replace("Slowroll", "Tumbleweed"),
        ORIGINAL.replace("enabled=1", "enabled=0"),
        ORIGINAL.replace("gpgcheck=1", "gpgcheck=0"),
        format!("{ORIGINAL}repo_gpgcheck=false\n"),
        ORIGINAL.replace("https:", "http:"),
    ] {
        fs::write(&live, &text).unwrap();
        assert!(edit(dir, GWDG, FAU, false).is_err());
        assert_eq!(fs::read_to_string(&live).unwrap(), text);
    }
    fs::remove_file(&live).unwrap();
    fs::write(dir.join("actual"), ORIGINAL).unwrap();
    symlink("actual", &live).unwrap();
    assert!(edit(dir, GWDG, FAU, false).is_err());
}

#[test]
fn a_stale_or_forged_request_cannot_replace_another_setting() {
    let temp = fixture();
    let dir = temp.path();
    assert!(edit(dir, FAU, GWDG, false).is_err());
    for target in ["https://example.org/", "http://ftp.fau.de/", GWDG, "--help"] {
        assert!(edit(dir, GWDG, target, false).is_err());
    }
    edit(dir, GWDG, FAU, false).unwrap();
    let edited = ORIGINAL.replace(GWDG, FAU).replace("90", "92");
    fs::write(dir.join("Packman.repo"), &edited).unwrap();
    assert!(edit(dir, FAU, GWDG, true).is_err());
    assert_eq!(
        fs::read_to_string(dir.join("Packman.repo")).unwrap(),
        edited
    );
}

#[test]
fn inherited_signing_policy_and_other_bytes_are_preserved() {
    let temp = fixture();
    let live = temp.path().join("Packman.repo");
    let text = format!("[Packman]\nenabled=1\nautorefresh=1\nbaseurl={GWDG}");
    fs::write(&live, &text).unwrap();
    edit(temp.path(), GWDG, FAU, false).unwrap();
    assert_eq!(fs::read_to_string(&live).unwrap(), text.replace(GWDG, FAU));
    edit(temp.path(), FAU, GWDG, true).unwrap();
    assert_eq!(fs::read_to_string(&live).unwrap(), text);
}

#[test]
fn interrupted_change_recovers_only_an_exact_original_after_fresh_consent() {
    let temp = fixture();
    let dir = temp.path();
    let live = dir.join("Packman.repo");
    let backup = dir.join("Packman.repo.stacer-plus-backup");
    let saved = format!("{FAU}\n{ORIGINAL}");
    // Power loss before apply, or after restoring the live file but before unlink.
    fs::write(&backup, &saved).unwrap();
    fs::set_permissions(&backup, fs::Permissions::from_mode(0o644)).unwrap();
    let review = config::snapshot(dir).unwrap();
    assert_eq!(review.settings.previous, None);
    assert!(worker::run(dir, FAU, false, &mut Vec::new(), || false).is_err());
    assert_eq!(fs::read_to_string(&backup).unwrap(), saved);
    let edited = ORIGINAL.replace("keep", "changed");
    fs::write(&live, &edited).unwrap();
    assert!(config::snapshot(dir).is_err());
    assert!(config::change(dir, GWDG, FAU, false, &review).is_err());
    assert_eq!(fs::read_to_string(&live).unwrap(), edited);
    fs::write(&live, ORIGINAL).unwrap();
    edit(dir, GWDG, PACKMAN[2], false).unwrap();
    assert_eq!(
        fs::read_to_string(&backup).unwrap(),
        format!("{}\n{ORIGINAL}", PACKMAN[2])
    );
    edit(dir, PACKMAN[2], GWDG, true).unwrap();
    assert_eq!(fs::read_to_string(live).unwrap(), ORIGINAL);
    assert!(!backup.exists());
}

#[test]
fn interrupted_staging_does_not_block_retries_or_replace_unrelated_files() {
    let temp = fixture();
    let dir = temp.path();
    let leftovers = [".stacer-plus-Packman.tmp", ".stacer-plus-Packman.save"];
    for name in leftovers {
        fs::write(dir.join(name), "unrelated").unwrap();
    }
    edit(dir, GWDG, FAU, false).unwrap();
    edit(dir, FAU, GWDG, true).unwrap();
    for name in leftovers {
        assert_eq!(fs::read_to_string(dir.join(name)).unwrap(), "unrelated");
    }
}

#[test]
fn interrupted_change_rejects_replaced_or_linked_backups() {
    let temp = fixture();
    let dir = temp.path();
    let backup = dir.join("Packman.repo.stacer-plus-backup");
    fs::write(&backup, format!("{FAU}\n{ORIGINAL}")).unwrap();
    fs::set_permissions(&backup, fs::Permissions::from_mode(0o644)).unwrap();
    let review = config::snapshot(dir).unwrap();
    fs::write(&backup, format!("{}\n{ORIGINAL}", PACKMAN[2])).unwrap();
    assert!(config::change(dir, GWDG, FAU, false, &review).is_err());
    fs::hard_link(&backup, dir.join("other")).unwrap();
    assert!(config::snapshot(dir).is_err());
    assert_eq!(
        fs::read_to_string(dir.join("Packman.repo")).unwrap(),
        ORIGINAL
    );
}

#[test]
fn invalid_or_unsafe_backup_blocks_an_edit() {
    let temp = fixture();
    let dir = temp.path();
    let backup = dir.join("Packman.repo.stacer-plus-backup");
    fs::write(&backup, format!("https://example.org/\n{ORIGINAL}")).unwrap();
    assert!(edit(dir, GWDG, FAU, false).is_err());
    fs::remove_file(&backup).unwrap();
    symlink("missing", &backup).unwrap();
    assert!(edit(dir, GWDG, FAU, false).is_err());
    assert!(backup.is_symlink());
    assert_eq!(
        fs::read_to_string(dir.join("Packman.repo")).unwrap(),
        ORIGINAL
    );
}

#[test]
fn an_edit_cannot_make_its_own_backup_unreadable() {
    let temp = fixture();
    let dir = temp.path();
    let text = format!("{ORIGINAL}#{}", "a".repeat(65535 - ORIGINAL.len()));
    fs::write(dir.join("Packman.repo"), &text).unwrap();
    assert!(edit(dir, GWDG, FAU, false).is_err());
    assert_eq!(fs::read_to_string(dir.join("Packman.repo")).unwrap(), text);
}

fn inspect(reviews: &mut Reviews, dir: &Path) -> MirrorChange {
    let report = reviews.inspect(dir, NOW, |url, range| {
        if url.starts_with(PACKMAN[2]) {
            return Err("offline".into());
        }
        Ok(if range {
            sample()
        } else {
            INDEX.as_bytes().to_vec()
        })
    });
    let settings = report.settings.unwrap();
    MirrorChange {
        review: report.review,
        current: settings.current,
        restore: settings.previous.is_some(),
        target: settings.previous.unwrap_or_else(|| FAU.into()),
    }
}

#[test]
fn unsupported_sources_never_trigger_network_requests_or_enable_edits() {
    let temp = fixture();
    fs::write(
        temp.path().join("Packman.repo"),
        format!("{ORIGINAL}service=custom\n"),
    )
    .unwrap();
    let mut reviews = Reviews::default();
    let report = reviews.inspect(temp.path(), NOW, |_, _| panic!("unexpected download"));
    assert!(report.settings.is_err());
    assert!(report.oss.is_empty() && report.packman.is_empty());
    assert!(reviews.current.is_none());
}

#[test]
fn oss_still_works_when_packman_is_missing_and_is_never_selectable() {
    let temp = tempfile::tempdir().unwrap();
    let oss = temp.path().join("openSUSE:repo-oss.repo");
    let original = "[openSUSE:repo-oss]\nenabled=1\nservice=openSUSE\nbaseurl=https://download.opensuse.org/slowroll/repo/oss/\n";
    fs::write(&oss, original).unwrap();
    fs::set_permissions(&oss, fs::Permissions::from_mode(0o644)).unwrap();
    let mut reviews = Reviews::default();
    let report = reviews.inspect(temp.path(), NOW, |url, range| {
        assert!(url.contains("/slowroll/repo/oss/repodata/"));
        if !range {
            return Ok(INDEX.replace(".xml.gz", ".xml.zst").into_bytes());
        }
        let mut data = sample();
        data[..4].copy_from_slice(b"\x28\xb5\x2f\xfd");
        Ok(data)
    });
    assert_eq!(report.oss.len(), 3);
    assert!(report.oss.iter().all(|row| row.result.is_ok()));
    assert!(report.packman.is_empty() && reviews.current.is_none());
    assert_eq!(fs::read_to_string(oss).unwrap(), original);
}

#[test]
fn worker_needs_consent_and_rechecks_the_review_before_writing() {
    let temp = fixture();
    let dir = temp.path();
    let live = dir.join("Packman.repo");
    let mut output = Vec::new();
    assert!(worker::run(dir, FAU, false, &mut output, || false).is_err());
    assert_eq!(fs::read_to_string(&live).unwrap(), ORIGINAL);
    assert!(worker::run(dir, OSS[0], false, &mut Vec::new(), || true).is_err());
    let changed = ORIGINAL.replace("priority=90", "priority=91");
    assert!(worker::run(dir, FAU, false, &mut Vec::new(), || {
        fs::write(&live, &changed).unwrap();
        true
    })
    .is_err());
    assert_eq!(fs::read_to_string(&live).unwrap(), changed);
    let mut reviews = Reviews::default();
    inspect(&mut reviews, dir);
    let review = reviews.current.unwrap();
    assert!(!worker::matches_review(output.as_slice(), &review));
    let mut output = Vec::new();
    worker::run(dir, FAU, false, &mut output, || true).unwrap();
    assert!(worker::matches_review(output.as_slice(), &review));
    assert!(worker::run(dir, GWDG, false, &mut Vec::new(), || true).is_err());
    worker::run(dir, GWDG, true, &mut Vec::new(), || true).unwrap();
    assert_eq!(fs::read_to_string(live).unwrap(), changed);
}

#[test]
fn failed_foreign_expired_or_forged_choices_do_not_reach_authorization() {
    let temp = fixture();
    let dir = temp.path();
    let mut reviews = Reviews::default();
    let state = OperationState::new();
    let reject = |_: &Review, _: &MirrorChange| panic!("must not authorize");
    for target in [PACKMAN[2], OSS[0], "https://example.org/", GWDG] {
        let mut request = inspect(&mut reviews, dir);
        request.target = target.into();
        assert!(reviews.change(&state, dir, &request, reject).is_err());
    }
    let stale = inspect(&mut reviews, dir);
    inspect(&mut reviews, dir);
    assert!(reviews.change(&state, dir, &stale, reject).is_err());
    let mut request = inspect(&mut reviews, dir);
    request.restore = true;
    assert!(reviews.change(&state, dir, &request, reject).is_err());
    let request = inspect(&mut reviews, dir);
    reviews.current.as_mut().unwrap().created -= REVIEW_TTL;
    assert!(reviews.change(&state, dir, &request, reject).is_err());
    assert!(!state.is_busy());
}

#[test]
fn apply_and_restore_need_separate_one_use_reviews_and_the_operation_guard() {
    let temp = fixture();
    let dir = temp.path();
    let mut reviews = Reviews::default();
    let state = OperationState::new();
    let commit = |review: &Review, req: &MirrorChange| {
        assert!(state.is_busy());
        config::change(
            dir,
            &req.current,
            &req.target,
            req.restore,
            &review.snapshot,
        )
        .unwrap();
        Ok(())
    };
    let apply = inspect(&mut reviews, dir);
    let busy = state.begin("other-operation").unwrap();
    assert_eq!(
        reviews
            .change(&state, dir, &apply, commit)
            .unwrap_err()
            .code,
        "busy"
    );
    drop(busy);
    let apply = inspect(&mut reviews, dir);
    reviews.change(&state, dir, &apply, commit).unwrap();
    assert!(!state.is_busy());
    assert!(reviews.current.is_none());
    let restore = inspect(&mut reviews, dir);
    assert!(restore.restore);
    reviews.change(&state, dir, &restore, commit).unwrap();
    assert!(reviews.change(&state, dir, &apply, commit).is_err());
    assert_eq!(
        fs::read_to_string(dir.join("Packman.repo")).unwrap(),
        ORIGINAL
    );
}

#[test]
fn a_comment_only_edit_or_replaced_backup_invalidates_a_review() {
    let temp = fixture();
    let dir = temp.path();
    let mut reviews = Reviews::default();
    let state = OperationState::new();
    let reject = |_: &Review, _: &MirrorChange| panic!("stale review");
    let request = inspect(&mut reviews, dir);
    let live = dir.join("Packman.repo");
    fs::write(&live, ORIGINAL.replace("keep", "edit")).unwrap();
    assert_eq!(
        reviews
            .change(&state, dir, &request, reject)
            .unwrap_err()
            .code,
        "review_required"
    );
    edit(dir, GWDG, FAU, false).unwrap();
    let request = inspect(&mut reviews, dir);
    fs::write(
        dir.join("Packman.repo.stacer-plus-backup"),
        format!("{FAU}\n{ORIGINAL}"),
    )
    .unwrap();
    assert!(reviews.change(&state, dir, &request, reject).is_err());
    assert_eq!(
        fs::read_to_string(live).unwrap(),
        ORIGINAL.replace("keep", "edit").replace(GWDG, FAU)
    );
}
