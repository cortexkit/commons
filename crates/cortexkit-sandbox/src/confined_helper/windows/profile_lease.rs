use super::{cache, check_cancellation, ConfinedHelperOptions};
use std::fs;
use std::io;
use std::os::windows::io::OwnedHandle;
use std::path::Path;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Security::Isolation::{
    CreateAppContainerProfile, DeleteAppContainerProfile, GetAppContainerFolderPath,
};
use windows_sys::Win32::Security::{FreeSid, PSID};
use windows_sys::Win32::System::Com::CoTaskMemFree;

const PREFIX: &str = "CortexKit.Helper.";
const SUFFIX: &str = ".lease";
const PROFILE_NOT_FOUND: i32 = 0x8007_0002_u32 as i32;
const PROFILE_ALREADY_EXISTS: i32 = 0x8007_00b7_u32 as i32;

#[derive(Debug)]
pub(super) struct Lease {
    name: Vec<u16>,
    marker: OwnedHandle,
    owns_profile: bool,
}

impl Lease {
    pub(super) fn register(
        root: &Path,
        options: &ConfinedHelperOptions,
    ) -> io::Result<(Self, Sid)> {
        sweep(root, options)?;
        check_cancellation(options)?;
        let name = format!("{PREFIX}{}", cache::random_name()?);
        let marker = cache::make_marker(&root.join(format!("{name}{SUFFIX}")))?;
        let mut lease = Self {
            name: name.encode_utf16().chain([0]).collect(),
            marker,
            owns_profile: false,
        };
        check_cancellation(options)?;
        lease.owns_profile = true;
        let mut sid = null_mut();
        // SAFETY: the name is terminated, no capabilities are requested, and
        // sid is writable. The lease already exists if the caller dies here.
        let result = unsafe {
            CreateAppContainerProfile(
                lease.name.as_ptr(),
                lease.name.as_ptr(),
                lease.name.as_ptr(),
                null(),
                0,
                &mut sid,
            )
        };
        if result == PROFILE_ALREADY_EXISTS {
            lease.owns_profile = false;
        }
        if result < 0 || sid.is_null() {
            return Err(io::Error::other(format!(
                "register AppContainer profile: HRESULT {result:#x}"
            )));
        }
        Ok((lease, Sid(sid)))
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        if !self.owns_profile || delete(&self.name) {
            cache::remove_marker(&self.marker);
        }
    }
}

pub(super) struct Sid(pub(super) PSID);

impl Sid {
    pub(super) fn local_data(&self) -> io::Result<Vec<u16>> {
        let sid: Vec<_> = cache::sid_text(self.0)?.encode_utf16().chain([0]).collect();
        let mut data = null_mut();
        // SAFETY: sid is a terminated SID string and data is a writable pointer.
        let result = unsafe { GetAppContainerFolderPath(sid.as_ptr(), &mut data) };
        if result < 0 || data.is_null() {
            return Err(io::Error::other(format!(
                "find AppContainer local data: HRESULT {result:#x}"
            )));
        }
        // SAFETY: data is a terminated string allocated by the COM task allocator.
        unsafe {
            let mut len = 0;
            while *data.add(len) != 0 {
                len += 1;
            }
            let path = std::slice::from_raw_parts(data, len).to_vec();
            CoTaskMemFree(data.cast());
            Ok(path)
        }
    }
}

impl Drop for Sid {
    fn drop(&mut self) {
        // SAFETY: CreateAppContainerProfile returned this SID.
        unsafe { FreeSid(self.0) };
    }
}

fn delete(name: &[u16]) -> bool {
    // SAFETY: only terminated, launcher-owned profile names reach this call.
    let result = unsafe { DeleteAppContainerProfile(name.as_ptr()) };
    result >= 0 || result == PROFILE_NOT_FOUND
}

fn sweep(root: &Path, options: &ConfinedHelperOptions) -> io::Result<()> {
    let Ok(entries) = fs::read_dir(root) else {
        return Ok(());
    };
    for entry in entries.flatten() {
        check_cancellation(options)?;
        let file = entry.file_name();
        let Some(name) = file.to_str().and_then(|file| file.strip_suffix(SUFFIX)) else {
            continue;
        };
        let Some(id) = name.strip_prefix(PREFIX) else {
            continue;
        };
        if id.len() != 32
            || !id
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        {
            continue;
        }
        // The live launcher holds this file exclusively. A crashed launcher
        // releases it and the job handle; a failed deletion leaves the marker
        // intact for another attempt after Windows finishes ending the child.
        if let Ok(marker) = cache::open_stale_marker(&entry.path()) {
            if delete(&name.encode_utf16().chain([0]).collect::<Vec<_>>()) {
                cache::remove_marker(&marker);
            }
        }
    }
    Ok(())
}
