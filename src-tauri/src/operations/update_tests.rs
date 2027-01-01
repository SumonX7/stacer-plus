use super::updates::*;
use super::*;
use stacer_plus_shared::UpdateAction;
use std::os::unix::fs::PermissionsExt;

const XML: &str = r#"<stream><install-summary download-size="20086433" packages-to-change="4" need-reboot="1" need-restart="0">
<to-install><solvable type="package" name="added" arch="noarch" edition="2" repository="main"/></to-install>
<to-remove><solvable type="package" name="old" arch="noarch" edition="1" repository="@System"/></to-remove>
<to-downgrade><solvable type="package" name="demo" arch="x86_64" edition="2" edition-old="3" arch-old="x86_64" repository="extra"/></to-downgrade>
<to-change-vendor><solvable type="package" name="demo" arch="x86_64" edition="2" edition-old="3" arch-old="x86_64" repository="extra"/></to-change-vendor>
<to-upgrade><solvable type="package" name="another" arch="x86_64" edition="5" edition-old="4" arch-old="x86_64" repository="main"/></to-upgrade>
</install-summary></stream>"#;

#[test]
fn planned_download_and_vendor_changes_are_part_of_review() {
    let plan = parse_summary(XML).unwrap();
    assert_eq!(plan.download_bytes, Some(20_086_433));
    assert_eq!(plan.affected, 4);
    assert!(plan.reboot);
    for change in ["Install", "Remove", "Downgrade", "Vendor change", "Upgrade"] {
        assert!(plan.changes.iter().any(|s| s.starts_with(change)));
    }
    assert_eq!(
        parse_summary(&XML.replace("download-size=\"20086433\"", ""))
            .unwrap()
            .download_bytes,
        None
    );
    assert_eq!(
        parse_summary(&XML.replace("20086433", "0"))
            .unwrap()
            .download_bytes,
        Some(0)
    );
    for changed in [
        XML.replace("20086433", "123"),
        XML.replace("extra", "other"),
        XML.replace("edition-old=\"3", "edition-old=\"8"),
        XML.replace("to-change-vendor", "to-change-arch"),
    ] {
        assert_ne!(plan, parse_summary(&changed).unwrap());
    }
}

#[test]
fn incomplete_or_unrecognized_solver_output_is_never_confirmable() {
    for bad in [
        XML.replace("packages-to-change=\"4\"", ""),
        XML.replace("change=\"4\"", "change=\"4x\""),
        XML.replace("20086433", "12.3"),
        XML.replace("name=\"added\"", "name=\"  \""),
        XML.replace("need-restart=\"0\"", "need-restart=\"unknown\""),
        XML.replace("</stream>", ""),
        XML.replace(
            "</stream>",
            "<install-summary packages-to-change=\"0\"/></stream>",
        ),
        XML.replace("</to-upgrade>", "<unknown/></to-upgrade>"),
    ] {
        assert!(parse_summary(&bad).is_err(), "{bad}");
    }
    for bad in [
        "<stream/>".into(),
        XML.replace("change=\"4\"", "change=\"5\""),
        XML.replace("to-install", "to-unrecognized"),
        XML.replace("name=\"added\"", ""),
        XML.replace("20086433", "-1"),
        XML.replace(
            "</stream>",
            "<message type=\"error\">bad repo</message></stream>",
        ),
    ] {
        assert!(parse_summary(&bad).is_err(), "{bad}");
    }
}

#[test]
fn update_worker_rechecks_and_requires_explicit_approval_of_selected_mode() {
    for (action, reply, recheck, apply) in [
        (UpdateAction::Rpm, None, 0, false),
        (UpdateAction::Rpm, Some(b'y'), 0, false),
        (UpdateAction::DistUpgrade, Some(b'N'), 0, false),
        (UpdateAction::Rpm, Some(b'Y'), 106, false),
        (UpdateAction::DistUpgrade, Some(b'Y'), 1, false),
        (UpdateAction::Rpm, Some(b'Y'), 0, true),
        (UpdateAction::DistUpgrade, Some(b'Y'), 0, true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fixture");
        std::fs::write(
            &path,
            format!(
                r#"#!/bin/sh
cd '{}' || exit 1
case "$*" in
  *--dry-run*)
    if test -f checked; then
      echo '{}'
      exit {}
    fi
    touch checked
    echo '{}';;
  *) echo "$*" > commit;;
esac
"#,
                dir.path().display(),
                if recheck == 1 {
                    XML.replace("extra", "different")
                } else {
                    XML.into()
                },
                if recheck == 106 { 106 } else { 0 },
                XML
            ),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        let result = worker(action, &path, || reply, &mut Vec::new());
        assert_eq!(result.is_ok(), apply);
        let commit = dir.path().join("commit");
        assert_eq!(commit.exists(), apply);
        if apply {
            let args = std::fs::read_to_string(commit).unwrap();
            assert!(args.contains("--no-refresh"));
            assert_eq!(args.contains(" dup "), action == UpdateAction::DistUpgrade);
            assert_eq!(args.contains(" update "), action == UpdateAction::Rpm);
        }
    }
}

#[test]
fn unreviewed_actions_do_not_start_a_package_manager() {
    let state = OperationState::new();
    for action in [
        UpdateAction::Rpm,
        UpdateAction::DistUpgrade,
        UpdateAction::Flatpak,
        UpdateAction::Snap,
    ] {
        let request = UpdateRequest {
            operation_id: "op-unreviewed".into(),
            action,
            reviewed_plan: None,
        };
        assert_eq!(
            apply_updates(&state, Path::new("."), request)
                .unwrap_err()
                .code,
            "review_required"
        );
    }
}

#[test]
fn cancelling_a_review_discards_pending_update_and_cleanup_reviews() {
    let state = OperationState::new();
    let token = state.review_token();
    *state.update.lock().unwrap() = Some(ReviewSession {
        child: None,
        request: (UpdateAction::Rpm, UpdatePlan::default()),
    });
    *state.unused.lock().unwrap() = Some(UpdatePlan {
        affected: 1,
        ..UpdatePlan::default()
    });

    state.cancel_review();

    assert!(state.update.lock().unwrap().is_none());
    assert!(state.unused.lock().unwrap().is_none());
    assert!(!state.review_is_current(token));
}

#[test]
fn app_updates_are_bound_to_scoped_targets_and_versions() {
    let mut item = stacer_plus_shared::UpdateItem {
        id: "flatpak:user:org.example.Demo/x86_64/stable".into(),
        name: "org.example.Demo".into(),
        display_name: "Demo".into(),
        summary: String::new(),
        current_version: Some("1".into()),
        available_version: Some("2".into()),
        arch: Some("x86_64".into()),
        source: PackageSource::Flatpak,
        installation: Some("user".into()),
        repository: Some("flathub".into()),
        kind: Some("flatpak".into()),
        security: false,
        size_bytes: Some(125),
    };
    let (plan, _) = app_plan(UpdateAction::Flatpak, vec![item.clone()]).unwrap();
    assert_eq!(
        plan.commands,
        ["flatpak update --noninteractive --user org.example.Demo/x86_64/stable"]
    );
    assert_eq!(plan.download_bytes, Some(125));
    item.available_version = Some("3".into());
    assert_ne!(
        app_plan(UpdateAction::Flatpak, vec![item.clone()])
            .unwrap()
            .0,
        plan
    );
    item.installation = Some("system".into());
    assert!(app_plan(UpdateAction::Flatpak, vec![item.clone()]).is_err());
    assert!(app_plan(UpdateAction::Snap, vec![item]).is_err());
    assert!(app_plan(UpdateAction::Snap, vec![]).is_err());
    let snaps =
        packages::parse_snap_updates("demo 2 123 latest/stable example -\n", &Default::default());
    let (plan, _) = app_plan(UpdateAction::Snap, snaps).unwrap();
    assert_eq!(plan.commands, ["pkexec snap refresh demo"]);
    assert_eq!(plan.download_bytes, None);
    let rebuilt =
        packages::parse_snap_updates("demo 2 124 latest/stable example -\n", &Default::default());
    assert_ne!(app_plan(UpdateAction::Snap, rebuilt).unwrap().0, plan);
}

#[test]
fn zypper_information_and_partial_failure_are_source_specific() {
    for (code, success, hint) in [
        (102, true, "reboot"),
        (103, true, "package manager"),
        (106, false, "skipped"),
        (107, false, "script"),
    ] {
        let status = RunOutcome {
            success: false,
            exit_code: Some(code),
        };
        let (ok, message) = zypper_result(&status, "Done.");
        assert_eq!(ok, success);
        assert!(message.to_lowercase().contains(hint));
        assert!(outcome_summary(&status, "Done.").contains("failed"));
    }
}

#[test]
fn reports_only_known_progress_and_never_scales_file_percent_by_total() {
    let state = OperationState::new();
    let id = "op-progress";
    let _guard = state.begin(id).unwrap();
    read_stream(
        b"<download url=\"https://example.invalid/test.rpm\" percent=\"42\" rate=\"1250000\"/>\r"
            .as_slice(),
        state.clone(),
        id.into(),
    );
    let progress = state.snapshot_log().progress.unwrap();
    assert!(
        progress.contains("42%") && progress.contains("1.25 MB/s") && progress.contains("file")
    );
    assert!(!progress.contains(" of "));
    read_stream(
        b"<progress name=\"Installing demo\" value=\"70\"/>\n".as_slice(),
        state.clone(),
        id.into(),
    );
    assert_eq!(
        state.snapshot_log().progress.as_deref(),
        Some("Installing demo · 70%")
    );
    read_stream(
        b"Downloading 1.5 MB / 3.0 MB 50% 800 kB/s\r".as_slice(),
        state.clone(),
        id.into(),
    );
    let progress = state.snapshot_log().progress.unwrap();
    assert!(progress.contains("1.50 MB / 3.00 MB") && progress.contains("0.80 MB/s"));
    read_stream(
        b"<progress name=\"Bad\" value=\"101\"/>\rRandom 20%\n".as_slice(),
        state.clone(),
        id.into(),
    );
    assert_eq!(state.snapshot_log().progress, Some(progress));
    drop(_guard);
    let _next = state.begin("op-next").unwrap();
    assert!(state.snapshot_log().progress.is_none());
}
