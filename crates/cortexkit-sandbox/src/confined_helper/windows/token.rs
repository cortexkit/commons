use super::{cache, check};
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{LocalFree, HANDLE};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::*;
use windows_sys::Win32::System::Threading::OpenProcessToken;

pub(super) fn verify(process: HANDLE, expected: Option<PSID>) -> io::Result<()> {
    let mut raw = null_mut();
    let rights = TOKEN_QUERY
        | if expected.is_some() {
            TOKEN_DUPLICATE
        } else {
            0
        };
    // SAFETY: process is a live handle and raw is writable.
    check(unsafe { OpenProcessToken(process, rights, &mut raw) })?;
    let token = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut result = 0u32;
    let mut size = 0;
    // SAFETY: TokenIsAppContainer returns a DWORD in the writable buffer.
    check(unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenIsAppContainer,
            (&mut result as *mut u32).cast(),
            4,
            &mut size,
        )
    })?;
    if result == 0 {
        return Err(io::Error::other("the token is not an AppContainer"));
    }
    let mut capabilities = TOKEN_GROUPS::default();
    // SAFETY: a zero-capability list fits the aligned TOKEN_GROUPS buffer. A
    // larger list is either returned with nonzero GroupCount or refused for size.
    check(unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenCapabilities,
            (&mut capabilities as *mut TOKEN_GROUPS).cast(),
            size_of::<TOKEN_GROUPS>() as u32,
            &mut size,
        )
    })?;
    if capabilities.GroupCount != 0 {
        return Err(io::Error::other("the AppContainer token has capabilities"));
    }
    if let Some(expected) = expected {
        verify_opt_out(&token, expected)?;
    }
    Ok(())
}

fn verify_opt_out(token: &OwnedHandle, expected: PSID) -> io::Result<()> {
    let package = cache::token_information(
        token,
        TokenAppContainerSid,
        size_of::<TOKEN_APPCONTAINER_INFORMATION>(),
    )?;
    let account = cache::token_information(token, TokenUser, size_of::<TOKEN_USER>())?;
    // SAFETY: both typed prefixes and their referenced SIDs are in the live
    // buffers from the corresponding token information queries.
    let package_sid =
        unsafe { (*package.as_ptr().cast::<TOKEN_APPCONTAINER_INFORMATION>()).TokenAppContainer };
    let account_sid = unsafe { (*account.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    if package_sid.is_null() || unsafe { EqualSid(package_sid, expected) } == 0 {
        return Err(io::Error::other("unexpected AppContainer SID"));
    }
    let package = cache::sid_text(package_sid)?;
    let account = cache::sid_text(account_sid)?;

    // Some supported Windows builds do not implement the direct LPAC token
    // query. Check the behavior that defines opt-out instead: access given to
    // the token's own package succeeds, but access given to all packages fails.
    let mut raw = null_mut();
    // SAFETY: DuplicateToken accepts a primary token and creates an impersonation
    // token suitable for AccessCheck without impersonating it on any thread.
    check(unsafe { DuplicateToken(token.as_raw_handle(), SecurityIdentification, &mut raw) })?;
    let token = unsafe { OwnedHandle::from_raw_handle(raw) };
    if !granted(&token, &account, &package)? || granted(&token, &account, "S-1-15-2-1")? {
        return Err(io::Error::other(
            "the AppContainer token did not verify as less privileged",
        ));
    }
    Ok(())
}

fn granted(token: &OwnedHandle, account: &str, package: &str) -> io::Result<bool> {
    // The user's ACE supplies the ordinary access check. The package ACE is
    // the only way to satisfy the additional AppContainer SID check.
    let sddl: Vec<_> = format!("O:{account}G:{account}D:(A;;0x1;;;{account})(A;;0x1;;;{package})")
        .encode_utf16()
        .chain([0])
        .collect();
    let mut descriptor = null_mut();
    // SAFETY: the string is terminated and descriptor receives a LocalFree-owned allocation.
    check(unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        )
    })?;
    let mapping = GENERIC_MAPPING::default();
    let mut privileges = PRIVILEGE_SET::default();
    let mut size = size_of_val(&privileges) as u32;
    let mut access = 0;
    let mut allowed = 0;
    // SAFETY: the token is an identification-level impersonation token, and
    // AccessCheck receives live buffers. Bit 1 is a test right, not a generic right.
    let result = check(unsafe {
        AccessCheck(
            descriptor,
            token.as_raw_handle(),
            1,
            &mapping,
            &mut privileges,
            &mut size,
            &mut access,
            &mut allowed,
        )
    });
    unsafe { LocalFree(descriptor) };
    result?;
    Ok(allowed != 0 && access == 1)
}
