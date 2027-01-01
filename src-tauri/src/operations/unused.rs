use super::*;
use glib::translate::{from_glib_full, FromGlibPtrContainer, ToGlibPtr};
use stacer_plus_shared::CleanupRequest;
use std::ptr::{null, null_mut};
use std::sync::OnceLock;

fn unavailable() -> IpcError {
    IpcError::new(
        "preview_failed",
        "Flatpak could not verify the unused runtimes in both installations. Nothing was removed.",
    )
}

// The CLI has no list-only equivalent to `uninstall --unused`. Load the
// read-only libflatpak API on demand so Flatpak stays optional.
fn unused_refs(scope: &str) -> Result<Vec<String>, IpcError> {
    type Object = *mut glib::gobject_ffi::GObject;
    type ErrorOut = *mut *mut glib::ffi::GError;
    type New = unsafe extern "C" fn(*mut libc::c_void, ErrorOut) -> Object;
    type List = unsafe extern "C" fn(
        Object,
        *const libc::c_char,
        *mut libc::c_void,
        ErrorOut,
    ) -> *mut glib::ffi::GPtrArray;
    type Format = unsafe extern "C" fn(Object) -> *mut libc::c_char;
    static LIB: OnceLock<Option<libloading::Library>> = OnceLock::new();
    let constructor = match scope {
        "system" => "flatpak_installation_new_system",
        "user" => "flatpak_installation_new_user",
        _ => return Err(unavailable()),
    };
    // SAFETY: libflatpak.so.0 stays loaded for the lifetime of its GTypes.
    // The installation and formatted strings are transfer-full. The returned
    // GPtrArray is transfer-container: retain each FlatpakInstalledRef (a
    // FlatpakRef subclass) before releasing the array. All optional inputs are null.
    unsafe {
        let lib = LIB
            .get_or_init(|| libloading::Library::new("libflatpak.so.0").ok())
            .as_ref()
            .ok_or_else(unavailable)?;
        let new = lib.get::<New>(constructor).map_err(|_| unavailable())?;
        let list = lib
            .get::<List>("flatpak_installation_list_unused_refs")
            .map_err(|_| unavailable())?;
        let format = lib
            .get::<Format>("flatpak_ref_format_ref")
            .map_err(|_| unavailable())?;
        let ptr = new(null_mut(), null_mut());
        if ptr.is_null() {
            return Err(unavailable());
        }
        let installation: glib::Object = from_glib_full(ptr);
        let array = list(
            installation.to_glib_none().0,
            null(),
            null_mut(),
            null_mut(),
        );
        if array.is_null() {
            return Err(unavailable());
        }
        let count = (*array).len as usize;
        let refs: Vec<glib::Object> = FromGlibPtrContainer::from_glib_container(array);
        if refs.len() != count {
            return Err(unavailable());
        }
        refs.iter()
            .map(|item| {
                let text = format(item.to_glib_none().0);
                if text.is_null() {
                    return Err(unavailable());
                }
                let reference: glib::GString = from_glib_full(text);
                Ok(reference.to_string())
            })
            .collect()
    }
}

fn arguments(scope: &str, targets: &[String]) -> Vec<String> {
    let mut args = vec![
        format!("--{scope}"),
        "uninstall".into(),
        "--runtime".into(),
        "--no-related".into(),
        "--noninteractive".into(),
        "-y".into(),
    ];
    args.extend_from_slice(targets);
    args
}

fn cleanup_plan(scopes: &[(&str, Vec<String>)]) -> Result<UpdatePlan, IpcError> {
    let mut plan = UpdatePlan::default();
    for (scope, targets) in scopes {
        if !matches!(*scope, "user" | "system") {
            return Err(unavailable());
        }
        for target in targets {
            if !target
                .strip_prefix("runtime/")
                .is_some_and(updates::valid_ref)
            {
                return Err(unavailable());
            }
            plan.changes.push(format!("Remove · {scope} · {target}"));
        }
        if !targets.is_empty() {
            plan.commands
                .push(format!("flatpak {}", arguments(scope, targets).join(" ")));
        }
    }
    plan.affected = plan.changes.len();
    Ok(plan)
}

fn verify(review: &UpdatePlan, current: &UpdatePlan) -> Result<(), IpcError> {
    if review.affected == 0 || review != current {
        return Err(IpcError::new(
            "review_required",
            "Unused runtimes changed. Review the list again.",
        ));
    }
    Ok(())
}

fn scan() -> Result<[(&'static str, Vec<String>); 2], IpcError> {
    require_tool("flatpak", "Flatpak")?;
    let mut scopes = [
        ("system", unused_refs("system")?),
        ("user", unused_refs("user")?),
    ];
    for (_, refs) in &mut scopes {
        refs.sort();
        refs.dedup();
    }
    Ok(scopes)
}

pub(crate) fn preview_flatpak_unused(
    state: &OperationState,
    review_token: u64,
) -> Result<UpdatePlan, IpcError> {
    let _guard = state.begin("preview-unused")?;
    state.unused.lock().map_err(|_| unavailable())?.take();
    let plan = cleanup_plan(&scan()?)?;
    if plan.affected == 0 {
        return Err(IpcError::new(
            "no_updates",
            "There are no unused Flatpak runtimes.",
        ));
    }
    let mut slot = state.unused.lock().map_err(|_| unavailable())?;
    if !state.review_is_current(review_token) {
        return Err(IpcError::new(
            "review_required",
            "The review was cancelled. Nothing was changed.",
        ));
    }
    *slot = Some(plan.clone());
    Ok(plan)
}

pub(crate) fn cleanup_flatpak_unused(
    state: &OperationState,
    dir: &Path,
    request: CleanupRequest,
) -> Result<OperationResult, IpcError> {
    let started = Instant::now();
    let id = &request.operation_id;
    let _guard = state.begin(id)?;
    let reviewed = state
        .unused
        .lock()
        .map_err(|_| unavailable())?
        .take()
        .unwrap_or_default();
    verify(&reviewed, &request.reviewed_plan)?;
    let scopes = scan()?;
    verify(&reviewed, &cleanup_plan(&scopes)?)?;
    let batches = scopes
        .iter()
        .filter(|(_, refs)| !refs.is_empty())
        .map(|(scope, refs)| arguments(scope, refs))
        .collect();
    let outcome = updates::run_batches(state, id, PackageSource::Flatpak, batches)?;
    let summary = outcome_summary(&outcome, "Removed the reviewed unused Flatpak runtimes.");
    Ok(finalize(
        state,
        dir,
        id,
        "cleanup",
        "flatpak".into(),
        "Unused runtimes".into(),
        PackageSource::Flatpak,
        "Flatpak cleanup".into(),
        outcome.success,
        outcome.exit_code,
        summary,
        started.elapsed().as_millis() as u64,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires libflatpak and readable local installations; list only"]
    fn list_unused_runtimes_read_only() {
        let scopes = scan().unwrap();
        for (scope, refs) in &scopes {
            println!("{scope}: {} unused refs", refs.len());
        }
        assert_eq!(
            cleanup_plan(&scopes).unwrap().affected,
            scopes.iter().map(|(_, refs)| refs.len()).sum::<usize>()
        );
    }

    #[test]
    fn cleanup_only_targets_reviewed_runtime_refs_in_their_own_scope() {
        let reference = "runtime/org.demo.Platform/x86_64/24.08";
        let plan = cleanup_plan(&[("user", vec![reference.into()]), ("system", vec![])]).unwrap();
        assert_eq!(plan.affected, 1);
        assert_eq!(plan.commands, ["flatpak --user uninstall --runtime --no-related --noninteractive -y runtime/org.demo.Platform/x86_64/24.08"]);
        assert!(plan.changes[0].contains(reference));
        let changed = cleanup_plan(&[("system", vec![reference.into()])]).unwrap();
        assert_eq!(verify(&plan, &changed).unwrap_err().code, "review_required");
        assert!(verify(&plan, &plan).is_ok());
        assert!(verify(&UpdatePlan::default(), &UpdatePlan::default()).is_err());
        for bad in [
            "app/org.demo.Test/x86_64/stable",
            "runtime/../x86_64/stable",
            "--all",
            "runtime/org.demo.Test//stable",
        ] {
            assert!(cleanup_plan(&[("user", vec![bad.into()])]).is_err());
        }
    }
}
