//! Reads the proxy settings of Windows for this account.
//!
//! The function of the system is used, not the registry behind it: it knows whether
//! the administrator has set one proxy for all accounts, and which settings belong
//! to the connection in use, such as a VPN's.
#![allow(unsafe_code)]

use std::io;

use windows_sys::Win32::Foundation::{GlobalFree, ERROR_FILE_NOT_FOUND};
use windows_sys::Win32::Networking::WinHttp::{
    WinHttpGetIEProxyConfigForCurrentUser, WINHTTP_CURRENT_USER_IE_PROXY_CONFIG,
};

use super::{Reading, SystemProxies, WindowsSettings};

pub(super) fn read() -> Reading {
    let mut config = WINHTTP_CURRENT_USER_IE_PROXY_CONFIG::default();
    // SAFETY: the function only writes into the structure that it gets.
    if unsafe { WinHttpGetIEProxyConfigForCurrentUser(&mut config) } == 0 {
        let error = io::Error::last_os_error();
        // An account that never had such settings, for example that of a service.
        if error.raw_os_error() == Some(ERROR_FILE_NOT_FOUND as i32) {
            return Ok(SystemProxies::default());
        }
        return Err(error.to_string());
    }
    // SAFETY: after a success each of the three is null or a text that ends with a
    // zero and belongs to the caller. Each is taken once.
    let (script_address, proxy, exceptions) = unsafe {
        (
            take(config.lpszAutoConfigUrl),
            take(config.lpszProxy),
            take(config.lpszProxyBypass),
        )
    };
    let settings = WindowsSettings {
        proxy,
        exceptions,
        script_address: !script_address.is_empty(),
        script_detection: config.fAutoDetect != 0,
    };
    Ok(settings.into())
}

/// Copies the text and gives its memory back. Null counts as empty.
///
/// # Safety
///
/// `text` is null, or it ends with a zero, was allocated with `GlobalAlloc` and isn't
/// used afterwards.
unsafe fn take(text: *mut u16) -> String {
    if text.is_null() {
        return String::new();
    }
    let mut length = 0;
    while *text.add(length) != 0 {
        length += 1;
    }
    let copy = String::from_utf16_lossy(std::slice::from_raw_parts(text, length));
    GlobalFree(text.cast());
    copy
}
