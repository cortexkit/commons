use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Authorization::*;
use windows_sys::Win32::Security::*;

fn name(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn with_acl<T>(path: &Path, examine: impl FnOnce(*mut ACL) -> T) -> T {
    let (mut acl, mut descriptor) = (null_mut(), null_mut());
    // SAFETY: the name is terminated and the output pointers are writable.
    let result = unsafe {
        GetNamedSecurityInfoW(
            name(path).as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            &mut acl,
            null_mut(),
            &mut descriptor,
        )
    };
    assert_eq!(
        result,
        0,
        "read ACL for {path:?}: {}",
        io::Error::from_raw_os_error(result as i32)
    );
    assert!(!acl.is_null());
    let result = examine(acl);
    // SAFETY: the API transfers ownership of the security descriptor.
    unsafe { LocalFree(descriptor) };
    result
}

pub(super) fn snapshot(path: &Path) -> Vec<Vec<u8>> {
    // SAFETY: the descriptor owns this ACL and all ACEs for the entire snapshot.
    with_acl(path, |acl| unsafe {
        (0..u32::from((*acl).AceCount))
            .map(|index| {
                let mut ace = null_mut();
                assert_ne!(GetAce(acl, index, &mut ace), 0);
                let size = usize::from((*ace.cast::<ACE_HEADER>()).AceSize);
                std::slice::from_raw_parts(ace.cast::<u8>(), size).to_vec()
            })
            .collect()
    })
}

pub(super) fn protect(path: &Path) {
    with_acl(path, |acl| set(path, acl));
}

pub(super) fn allow_everyone_to_write(path: &Path) {
    let acl: Vec<_> = "D:(A;OICI;GA;;;WD)".encode_utf16().chain([0]).collect();
    let mut descriptor = null_mut();
    // SAFETY: the terminated SDDL and output variables are live throughout.
    unsafe {
        assert_ne!(
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                acl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut()
            ),
            0
        );
        let (mut present, mut acl, mut defaulted) = (0, null_mut(), 0);
        assert_ne!(
            GetSecurityDescriptorDacl(descriptor, &mut present, &mut acl, &mut defaulted),
            0
        );
        assert_ne!(present, 0);
        set(path, acl);
        LocalFree(descriptor);
    }
}

fn set(path: &Path, acl: *const ACL) {
    // SAFETY: callers own the live ACL for the duration of this call.
    let result = unsafe {
        SetNamedSecurityInfoW(
            name(path).as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            acl,
            null(),
        )
    };
    assert_eq!(
        result,
        0,
        "set ACL for {path:?}: {}",
        io::Error::from_raw_os_error(result as i32)
    );
}
