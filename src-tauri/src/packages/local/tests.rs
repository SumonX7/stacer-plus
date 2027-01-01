use super::*;
use crate::packages::{collect_local_in, scan_desktop_dirs};
use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use tempfile::{tempdir, TempDir};

struct Fixture {
    root: TempDir,
    home: PathBuf,
    launchers: PathBuf,
    mlai: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = tempdir().unwrap();
        let home = root.path().join("home");
        let launchers = home.join(".local/share/applications");
        let mlai = home.join("opt/ML AI Code/mlai-code");
        for dir in [
            &launchers,
            &home.join("Applications"),
            &home.join(".local/bin"),
        ] {
            fs::create_dir_all(dir).unwrap();
        }
        Self {
            root,
            home,
            launchers,
            mlai,
        }
    }

    fn launcher(&self, file: &str, name: &str, executable: &Path) -> PathBuf {
        let path = self.launchers.join(file);
        fs::write(
            &path,
            format!(
                "[Desktop Entry]\nType=Application\nName={name}\nExec=env MODE=wayland \"{}\" %U\n",
                executable.display()
            ),
        )
        .unwrap();
        path
    }

    fn inventory(&self) -> Vec<stacer_plus_shared::InstalledApp> {
        let entries = scan_desktop_dirs([self.launchers.clone()]);
        collect_local_in(
            &entries,
            &HashSet::new(),
            &mut vec![],
            &self.home,
            &self.mlai,
        )
    }

    fn appimage(&self, file: &str) -> PathBuf {
        let path = self.home.join("Applications").join(file);
        executable(&path, true);
        self.launcher("demo.desktop", "Demo", &path);
        path
    }

    fn zed(&self) -> PathBuf {
        let bundle = self.home.join(".local/zed.app");
        let cli = bundle.join("bin/zed");
        executable(&cli, false);
        executable(&bundle.join("libexec/zed-editor"), false);
        fs::create_dir_all(bundle.join("share/applications")).unwrap();
        fs::write(
            bundle.join("share/applications/dev.zed.Zed.desktop"),
            "[Desktop Entry]\nType=Application\nName=Zed\nExec=zed %U\n",
        )
        .unwrap();
        self.launcher("dev.zed.Zed.desktop", "Zed", &cli);
        symlink(&cli, self.home.join(".local/bin/zed")).unwrap();
        bundle
    }
}

fn executable(path: &Path, appimage: bool) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut bytes = [0; 64];
    bytes[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
    if appimage {
        bytes[8..11].copy_from_slice(b"AI\x02");
    }
    fs::write(path, bytes).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn only_owned_single_use_appimages_are_actionable() {
    for file in [
        "helium-0.23.4.1-x86_64.AppImage",
        "HermesBundled-1.1.1-linux-x86_64.AppImage",
        "Other App.appimage",
    ] {
        let f = Fixture::new();
        let path = f.appimage(file);
        let row = f.inventory().remove(0);
        assert!(
            !row.read_only && row.is_app && !row.launcher_missing,
            "{row:?}"
        );
        assert_eq!(row.size_bytes, 64);
        f.launcher("another.desktop", "Another", &path);
        let rows = f.inventory();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].read_only && rows[0].protected_reason.is_some());
    }
}

#[test]
fn rejects_renamed_elf_hardlinks_and_targets_outside_applications() {
    let f = Fixture::new();
    let path = f.appimage("test.AppImage");
    executable(&path, false);
    assert!(f.inventory()[0].read_only);
    executable(&path, true);
    let personal = f.home.join("personal.AppImage");
    fs::hard_link(&path, &personal).unwrap();
    assert!(f.inventory()[0].read_only);
    fs::remove_file(&path).unwrap();
    symlink(&personal, &path).unwrap();
    assert!(f.inventory()[0].read_only);
    f.launcher("demo.desktop", "Demo", &personal);
    assert!(f.inventory()[0].read_only);
}

#[test]
fn zed_counts_the_verified_bundle_and_rejects_unrecognized_contents_or_wrong_link() {
    let f = Fixture::new();
    let bundle = f.zed();
    let row = f.inventory().remove(0);
    assert_eq!(
        row.size_bytes,
        128 + fs::metadata(bundle.join("share/applications/dev.zed.Zed.desktop"))
            .unwrap()
            .len()
    );
    assert!(!row.read_only, "{row:?}");
    fs::write(bundle.join("project.txt"), "personal").unwrap();
    assert!(f.inventory()[0].read_only);
    fs::remove_file(bundle.join("project.txt")).unwrap();
    let link = f.home.join(".local/bin/zed");
    fs::remove_file(&link).unwrap();
    assert!(!f.inventory()[0].read_only);
    symlink(f.root.path(), &link).unwrap();
    assert!(f.inventory()[0].read_only);
}

#[test]
fn only_the_known_missing_launcher_can_be_cleaned_up() {
    let f = Fixture::new();
    let other = f.launcher("other.desktop", "Other", &f.mlai);
    assert!(f.inventory()[0].read_only);
    fs::remove_file(other).unwrap();
    f.launcher("mlai-code.desktop", "ML AI Code", &f.mlai);
    let row = f.inventory().remove(0);
    assert!(
        !row.is_app && row.launcher_missing && !row.read_only,
        "{row:?}"
    );
    assert_eq!(row.size_bytes, 0);
}

impl Fixture {
    fn plan(&self, id: &str) -> Result<Plan, &'static str> {
        let entries = scan_desktop_dirs([self.launchers.clone()]);
        find(id, &entries, &self.home, &self.mlai, &HashSet::new())
    }
}

#[test]
fn review_is_bound_to_discovered_files_and_detects_same_size_replacement() {
    let f = Fixture::new();
    let app = f.appimage("Demo.AppImage");
    let id = f.inventory().remove(0).id;
    let plan = f.plan(&id).unwrap();
    let changes = plan.changes().join("\n");
    assert!(changes.contains("64 B") && changes.contains(app.to_str().unwrap()));
    assert!(changes.contains(f.launchers.join("demo.desktop").to_str().unwrap()));
    assert_eq!(f.plan(&id).unwrap(), plan);
    assert!(f.plan("local:/opt/other").is_err());
    fs::rename(&app, app.with_extension("old")).unwrap();
    executable(&app, true);
    assert_ne!(f.plan(&id).unwrap(), plan);
    let entries = scan_desktop_dirs([f.launchers.clone()]);
    for owned in [&app, &f.launchers.join("demo.desktop")] {
        let owned = HashSet::from([owned.display().to_string()]);
        assert!(find(&id, &entries, &f.home, &f.mlai, &owned).is_err());
    }
}

#[test]
fn shared_action_hidden_launcher_and_redirected_parents_are_unsafe() {
    let f = Fixture::new();
    let app = f.appimage("Demo.AppImage");
    let id = f.inventory().remove(0).id;
    let other = f.launchers.join("other.desktop");
    fs::write(&other, format!("[Desktop Entry]\nName=Other\nNoDisplay=true\nExec=other\n[Desktop Action Open]\nExec={} %U\n", app.display())).unwrap();
    assert!(f.plan(&id).is_err());
    fs::remove_file(other).unwrap();
    let original = f.home.join("original");
    fs::rename(&f.launchers, &original).unwrap();
    symlink(&original, &f.launchers).unwrap();
    assert!(f.plan(&id).is_err());
}

#[test]
fn broken_launcher_review_never_includes_the_missing_target_or_its_directory() {
    let f = Fixture::new();
    let launcher = f.launcher("mlai-code.desktop", "ML AI Code", &f.mlai);
    let id = f.inventory().remove(0).id;
    let plan = f.plan(&id).unwrap();
    assert_eq!(plan.paths(), vec![launcher]);
    executable(&f.mlai, false);
    assert!(f.plan(&id).is_err());
}

#[test]
fn zed_review_covers_bundle_contents_and_the_link_itself() {
    let f = Fixture::new();
    let bundle = f.zed();
    let id = f.inventory().remove(0).id;
    let plan = f.plan(&id).unwrap();
    assert_eq!(
        plan.paths(),
        vec![
            bundle.clone(),
            f.home.join(".local/bin/zed"),
            f.launchers.join("dev.zed.Zed.desktop")
        ]
    );
    let editor = bundle.join("libexec/zed-editor");
    fs::rename(&editor, f.home.join("old-editor")).unwrap();
    executable(&editor, false);
    assert_ne!(plan, f.plan(&id).unwrap());
    f.launcher("other.desktop", "Other", &editor);
    assert!(f.plan(&id).is_err());
}

#[test]
fn confirmation_requires_the_same_operation_id_record_and_review_and_is_one_shot() {
    let f = Fixture::new();
    f.appimage("Demo.AppImage");
    let id = f.inventory().remove(0).id;
    let plan = f.plan(&id).unwrap();
    let changes = plan.changes();
    let cache = Mutex::new(None);
    for (op, target, review) in [
        ("op-other", id.as_str(), changes.as_slice()),
        ("op-demo", "local:/opt/ZCode", &changes),
        ("op-demo", id.as_str(), &[]),
    ] {
        remember(&cache, "op-demo", &id, || Ok(plan.clone())).unwrap();
        assert!(confirm(
            &cache,
            op,
            target,
            review,
            || Ok(plan.clone()),
            |_| panic!()
        )
        .is_err());
        assert!(confirm(
            &cache,
            "op-demo",
            &id,
            &changes,
            || Ok(plan.clone()),
            |_| panic!()
        )
        .is_err());
    }
    remember(&cache, "op-demo", &id, || Ok(plan.clone())).unwrap();
    cache.lock().unwrap().as_mut().unwrap().created -= Duration::from_secs(181);
    assert!(confirm(
        &cache,
        "op-demo",
        &id,
        &changes,
        || Ok(plan.clone()),
        |_| panic!()
    )
    .is_err());
}

#[test]
fn confirmation_rechecks_before_moving_only_the_reviewed_files_to_fixture_trash() {
    let f = Fixture::new();
    let app = f.appimage("Demo.AppImage");
    let profile = f.home.join("profile");
    fs::write(&profile, "personal").unwrap();
    let id = f.inventory().remove(0).id;
    let cache = Mutex::new(None);
    let check = || {
        f.plan(&id)
            .map_err(|reason| IpcError::new("unsafe", reason))
    };
    let changes = remember(&cache, "op-demo", &id, check).unwrap();
    fs::rename(&app, f.home.join("old")).unwrap();
    executable(&app, true);
    assert!(confirm(&cache, "op-demo", &id, &changes, check, |_| panic!()).is_err());
    let changes = remember(&cache, "op-demo", &id, check).unwrap();
    let trash = f.root.path().join("trash");
    fs::create_dir(&trash).unwrap();
    confirm(&cache, "op-demo", &id, &changes, check, |paths| {
        for path in paths {
            fs::rename(path, trash.join(path.file_name().unwrap())).unwrap();
        }
        Ok(())
    })
    .unwrap();
    assert!(trash.join("Demo.AppImage").is_file() && trash.join("demo.desktop").is_file());
    assert_eq!(fs::read_to_string(profile).unwrap(), "personal");
    assert!(confirm(&cache, "op-demo", &id, &changes, check, |_| panic!()).is_err());
}

#[test]
fn unknown_bundle_files_owned_children_and_unrelated_launcher_actions_are_preserved() {
    let f = Fixture::new();
    let bundle = f.zed();
    let id = f.inventory().remove(0).id;
    let mut owned = HashSet::new();
    record_owned(
        &format!("P\tzed\nF\t{}/libexec/zed-editor\n", bundle.display()),
        &f.home,
        &mut owned,
    );
    let entries = scan_desktop_dirs([f.launchers.clone()]);
    assert!(find(&id, &entries, &f.home, &f.mlai, &owned).is_err());
    let personal = bundle.join("share/applications/notes.txt");
    fs::write(&personal, "personal").unwrap();
    assert!(f.plan(&id).is_err());
    assert_eq!(fs::read_to_string(personal).unwrap(), "personal");

    let f = Fixture::new();
    f.appimage("Demo.AppImage");
    let launcher = f.launchers.join("demo.desktop");
    let text = fs::read_to_string(&launcher).unwrap();
    fs::write(
        launcher,
        format!("{text}[Desktop Action Other]\nExec=/opt/ZCode/zcode\n"),
    )
    .unwrap();
    assert!(f.inventory()[0].read_only);
}

#[test]
fn changed_launcher_and_noncanonical_ids_cannot_authorize_removal() {
    let f = Fixture::new();
    let app = f.appimage("Demo.AppImage");
    let entries = scan_desktop_dirs([f.launchers.clone()]);
    fs::write(f.launchers.join("demo.desktop"), "personal notes").unwrap();
    assert!(inspect(&entries[0], &app, &f.home, &f.mlai, &HashSet::new()).is_err());

    let alias = f.home.join("Applications/./Demo.AppImage");
    f.launcher("demo.desktop", "Demo", &alias);
    assert!(f.plan(&format!("local:{}", alias.display())).is_err());
}

#[test]
fn malformed_reference_and_unrelated_zed_bundle_action_block_removal() {
    let f = Fixture::new();
    let app = f.appimage("Demo.AppImage");
    fs::write(
        f.launchers.join("other.desktop"),
        format!("[Desktop Entry]\nHidden=true\nExec=\"{}\n", app.display()),
    )
    .unwrap();
    assert!(f.inventory()[0].read_only);

    let f = Fixture::new();
    let bundle = f.zed();
    fs::write(
        bundle.join(DESKTOP),
        "[Desktop Entry]\nName=Zed\nExec=zed %U\n[Desktop Action Other]\nExec=another-app\n",
    )
    .unwrap();
    assert!(f.inventory()[0].read_only);
}

#[test]
fn launcher_alias_cannot_bypass_rpm_ownership() {
    let f = Fixture::new();
    let app = f.appimage("Demo.AppImage");
    let owned = HashSet::from([f.launchers.join("demo.desktop").display().to_string()]);
    let entries = scan_desktop_dirs([f.home.join(".local/./share/applications")]);
    assert!(inspect(&entries[0], &app, &f.home, &f.mlai, &owned).is_err());
}

#[test]
fn zed_does_not_accept_a_directory_in_place_of_an_icon() {
    let f = Fixture::new();
    let bundle = f.zed();
    fs::create_dir_all(bundle.join("share/icons/hicolor/512x512/apps/zed.png")).unwrap();
    assert!(f.inventory()[0].read_only);
}
