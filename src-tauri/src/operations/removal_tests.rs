use super::*;
use std::os::unix::fs::PermissionsExt;

fn fixture(dir: &Path, script: &str) -> PathBuf {
    let path = dir.join("fixture");
    std::fs::write(
        &path,
        format!("#!/bin/sh\ncd '{}' || exit 1\n{script}\n", dir.display()),
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    path
}

const TARGET: &str = "rpm:demo:x86_64:1-2";

#[test]
fn one_authorization_covers_preview_option_change_retry_and_confirmation() {
    let dir = tempfile::tempdir().unwrap();
    let program = fixture(
        dir.path(),
        r#"
        echo prompt >>calls
        for expected in 0 1 1 Y; do
            test "$(dd bs=1 count=1 2>/dev/null)" = "$expected" || exit 7
            if test "$expected" = Y; then echo removed; exit 0; fi
            if test "$expected" = 1 && ! test -e retried; then
                touch retried
                echo '{"Err":{"code":"preview_failed","message":"busy","detail":null}}'
                continue
            fi
            echo '{"Ok":["remove  demo.x86_64  1-2"]}'
        done
    "#,
    );
    let plan = OperationPlan {
        title: String::new(),
        action: "uninstall",
        target: TARGET.into(),
        display_name: "demo".into(),
        source: PackageSource::Rpm,
        program,
        args: vec![],
        success_text: String::new(),
    };
    let state = OperationState::new();
    let mut request = RemoveRequest {
        operation_id: "op-unique".into(),
        id: TARGET.into(),
        remove_unused_deps: false,
        delete_data: false,
        reviewed_changes: vec![],
    };
    let _guard = state.begin(&request.operation_id).unwrap();
    assert_eq!(removal::review(&state, &request, &plan).unwrap().len(), 1);
    request.remove_unused_deps = true;
    assert_eq!(
        removal::review(&state, &request, &plan).unwrap_err().code,
        "preview_failed"
    );
    request.reviewed_changes = removal::review(&state, &request, &plan).unwrap();
    assert!(removal::confirm(&state, &request).unwrap().success);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("calls")).unwrap(),
        "prompt\n"
    );
    assert_eq!(state.lines_for(&request.operation_id), ["removed"]);
    assert!(removal::confirm(&state, &request).is_err());
}

#[test]
fn failed_second_preview_invalidates_the_old_plan_but_allows_retry() {
    for (input, should_commit) in [(b"01Y".as_slice(), false), (b"010Y", true)] {
        let dir = tempfile::tempdir().unwrap();
        let tool = fixture(
            dir.path(),
            r#"
            case "$*" in
                *--clean-deps*) exit 7;;
                *--dry-run*) echo '<stream><install-summary><to-remove><solvable name="demo" arch="x86_64" edition="1-2"/></to-remove></install-summary></stream>';;
                *) touch commit;;
            esac
        "#,
        );
        let mut commands = input.iter().copied();
        let result = removal::worker(TARGET, &tool, || commands.next(), &mut Vec::new());
        assert_eq!(result.is_ok(), should_commit);
        assert_eq!(dir.path().join("commit").exists(), should_commit);
    }
}

#[test]
fn worker_rechecks_plan_and_does_not_commit_on_change_or_cancel() {
    for (input, change, should_commit) in [
        (b"0Y".as_slice(), false, true),
        (b"0Y", true, false),
        (b"0", false, false),
        (b"Y", false, false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let tool = fixture(
            dir.path(),
            r#"
            case "$*" in
                *--dry-run*)
                    echo '<stream><install-summary><to-remove><solvable name="demo" arch="x86_64" edition="1-2"/>'
                    if test -f checked && test -f change; then echo '<solvable name="other" arch="noarch" edition="3"/>'; fi
                    touch checked
                    echo '</to-remove></install-summary></stream>';;
                *) echo "$*" >commit;;
            esac
        "#,
        );
        if change {
            std::fs::write(dir.path().join("change"), "").unwrap();
        }
        let mut commands = input.iter().copied();
        let outcome = removal::worker(TARGET, &tool, || commands.next(), &mut Vec::new());
        assert_eq!(outcome.is_ok(), should_commit);
        let commit = dir.path().join("commit");
        assert_eq!(commit.exists(), should_commit);
        if should_commit {
            assert_eq!(
                std::fs::read_to_string(commit).unwrap().trim(),
                "--non-interactive --no-refresh remove --no-clean-deps demo.x86_64=1-2"
            );
        }
    }
}
