use super::{
    cache, check, check_cancellation, readable_error, AsRawHandle, ConfineStartError,
    ConfinedHelperOptions, OwnedHandle,
};
use std::io;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{LocalFree, GENERIC_EXECUTE, GENERIC_READ, HANDLE};
use windows_sys::Win32::Security::Authorization::*;
use windows_sys::Win32::Security::Cryptography::{BCryptHash, BCRYPT_SHA256_ALG_HANDLE};
use windows_sys::Win32::Security::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::SystemServices::{
    ACCESS_ALLOWED_ACE_TYPE, ACCESS_DENIED_ACE_TYPE, ACCESS_DENIED_CALLBACK_ACE_TYPE,
    ACCESS_DENIED_CALLBACK_OBJECT_ACE_TYPE, ACCESS_DENIED_OBJECT_ACE_TYPE,
};

pub(super) const SID_ENV: &str = "CORTEXKIT_CONFINED_READABLE_SIDS";
const INHERIT: ACE_FLAGS = OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE;
const GRANT: u32 = FILE_GENERIC_READ | FILE_GENERIC_EXECUTE;

#[derive(Debug)]
pub(super) struct Directory {
    path: PathBuf,
    handle: OwnedHandle,
    _parents: Vec<OwnedHandle>,
}

pub(super) fn prepare(
    options: &ConfinedHelperOptions,
) -> Result<(Vec<Directory>, Vec<Capability>), ConfineStartError> {
    let mut directories = Vec::new();
    let mut capabilities = Vec::new();
    let Some(first) = options.readable.first() else {
        return Ok((directories, capabilities));
    };
    let account = cache::current_user().map_err(|error| readable_error(first, error))?;
    // Validate all paths before changing any ACL, even if a later path is invalid.
    let mut policies = Vec::new();
    for path in &options.readable {
        options.check_cancelled()?;
        let opened = Directory::open(path, options);
        options.check_cancelled()?;
        let directory = opened.map_err(|error| readable_error(path, error))?;
        let policy = (|| {
            let acl = Dacl::read(directory.handle.as_raw_handle())
                .map_err(during("read the folder's permissions"))?;
            acl.validate(&account)?;
            check_cancellation(options)?;
            Capability::derive(directory.handle.as_raw_handle(), &account)
                .map_err(during("name the folder's capability"))
        })();
        options.check_cancelled()?;
        policies.push(policy.map_err(|error| readable_error(path, error))?);
        #[cfg(test)]
        crate::confined_helper::start_tests::after_readable_directory();
        directories.push(directory);
    }
    for (directory, capability) in directories.iter().zip(policies) {
        options.check_cancelled()?;
        let grant = directory.grant(&account, &capability, options);
        options.check_cancelled()?;
        grant.map_err(|error| readable_error(&directory.path, error))?;
        if !capabilities
            .iter()
            .any(|other: &Capability| other.text == capability.text)
        {
            capabilities.push(capability);
        }
    }
    Ok((directories, capabilities))
}

impl Directory {
    fn open(path: &Path, options: &ConfinedHelperOptions) -> io::Result<Self> {
        let parents =
            cache::pin_ancestors(path, options).map_err(during("open the folders above"))?;
        check_cancellation(options)?;
        let handle = cache::open(
            path,
            READ_CONTROL | FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            true,
        )
        .map_err(during("open existing local directory"))?;
        Ok(Self {
            path: path.to_owned(),
            handle,
            _parents: parents,
        })
    }

    fn grant(
        &self,
        account: &str,
        capability: &Capability,
        options: &ConfinedHelperOptions,
    ) -> io::Result<()> {
        let access = Dacl::read(self.handle.as_raw_handle())?;
        access.validate(account)?;
        if access.has_grant(capability.sid())? {
            return Ok(());
        }
        let mut updated = access.with_grant(capability.sid())?;
        check_cancellation(options)?;
        // Ask for WRITE_DAC only if the folder does not already have the matching
        // capability ACE. The name still means the same folder: `self` holds it and every
        // folder above it open without sharing deletion, so none can be renamed.
        // (ReOpenFile on the folder's handle is refused with "Access is denied".)
        let handle = cache::open(
            &self.path,
            READ_CONTROL | WRITE_DAC,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            true,
        )
        .map_err(during("open the folder to change its permissions"))?;
        check_cancellation(options)?;
        // SAFETY: Windows copies the live ACL. Only its DACL is changed, with
        // normal NTFS inheritance (protected children keep their own DACLs).
        win32(unsafe {
            SetSecurityInfo(
                handle.as_raw_handle(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                updated.as_mut_ptr().cast(),
                null(),
            )
        })
        .map_err(during("change the folder's permissions"))
    }
}

struct Local(*mut std::ffi::c_void);

impl Drop for Local {
    fn drop(&mut self) {
        // SAFETY: API output allocations transferred to this wrapper use LocalFree.
        unsafe { LocalFree(self.0) };
    }
}

struct SidArray {
    sids: *mut PSID,
    len: u32,
}

impl Drop for SidArray {
    fn drop(&mut self) {
        // SAFETY: DeriveCapabilitySidsFromName allocates both each SID and the array.
        if !self.sids.is_null() {
            for index in 0..self.len as usize {
                unsafe { LocalFree(*self.sids.add(index)) };
            }
            unsafe { LocalFree(self.sids.cast()) };
        }
    }
}

pub(super) struct Capability {
    storage: SidArray,
    pub(super) text: String,
}

impl Capability {
    fn derive(handle: HANDLE, account: &str) -> io::Result<Self> {
        let mut name = vec![0u16; 32768];
        // SAFETY: the handle is live and the buffer accepts name.len() UTF-16 units.
        let len = unsafe {
            GetFinalPathNameByHandleW(
                handle,
                name.as_mut_ptr(),
                name.len() as u32,
                VOLUME_NAME_GUID | FILE_NAME_NORMALIZED,
            )
        } as usize;
        if len == 0 {
            return Err(io::Error::last_os_error());
        }
        if len >= name.len() {
            return Err(io::Error::other("resolved directory path is too long"));
        }
        let mut file_id = FILE_ID_INFO::default();
        // SAFETY: FileIdInfo writes exactly a FILE_ID_INFO to the live buffer.
        check(unsafe {
            GetFileInformationByHandleEx(
                handle,
                FileIdInfo,
                std::ptr::from_mut(&mut file_id).cast(),
                size_of_val(&file_id) as u32,
            )
        })?;
        // Include object identity so recreating a directory at the same path
        // doesn't give its helper access to the moved directory's old ACE.
        let mut identity: Vec<_> = account
            .encode_utf16()
            .chain([0])
            .chain(name[..len].iter().copied())
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect();
        identity.extend(file_id.FileId.Identifier);
        let mut digest = [0; 32];
        // SAFETY: SHA-256 needs no key; the input and fixed-size output are live.
        cache::ntstatus(unsafe {
            BCryptHash(
                BCRYPT_SHA256_ALG_HANDLE,
                null(),
                0,
                identity.as_ptr(),
                identity.len() as u32,
                digest.as_mut_ptr(),
                digest.len() as u32,
            )
        })?;
        let name: Vec<_> = format!("CortexKit.ConfinedHelper.Readable.{}", cache::hex(&digest))
            .encode_utf16()
            .chain([0])
            .collect();
        let mut groups = SidArray {
            sids: null_mut(),
            len: 0,
        };
        let mut storage = SidArray {
            sids: null_mut(),
            len: 0,
        };
        // SAFETY: the name is terminated and both sets of output pointers are writable.
        check(unsafe {
            DeriveCapabilitySidsFromName(
                name.as_ptr(),
                &mut groups.sids,
                &mut groups.len,
                &mut storage.sids,
                &mut storage.len,
            )
        })?;
        if storage.len != 1 || storage.sids.is_null() {
            return Err(io::Error::other("expected one named capability SID"));
        }
        // SAFETY: the API returned an array of exactly one SID.
        let text = cache::sid_text(unsafe { *storage.sids })?;
        Ok(Self { storage, text })
    }

    pub(super) fn sid(&self) -> PSID {
        // SAFETY: construction requires exactly one SID and owns its allocation.
        unsafe { *self.storage.sids }
    }
}

struct Dacl {
    owner: PSID,
    acl: *const ACL,
    _descriptor: Local,
}

impl Dacl {
    fn read(handle: HANDLE) -> io::Result<Self> {
        let (mut owner, mut acl, mut descriptor) = (null_mut(), null_mut(), null_mut());
        // SAFETY: the live directory handle has READ_CONTROL; the output
        // descriptor owns the returned ACL and owner pointers.
        win32(unsafe {
            GetSecurityInfo(
                handle,
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                &mut owner,
                null_mut(),
                &mut acl,
                null_mut(),
                &mut descriptor,
            )
        })?;
        let descriptor = Local(descriptor);
        if owner.is_null() || acl.is_null() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "expected an owner and a non-null directory ACL",
            ));
        }
        Ok(Self {
            owner,
            acl,
            _descriptor: descriptor,
        })
    }

    fn count(&self) -> u32 {
        // SAFETY: GetSecurityInfo returned a non-null ACL in the live descriptor.
        u32::from(unsafe { (*self.acl).AceCount })
    }

    fn ace(&self, index: u32) -> io::Result<*const ACE_HEADER> {
        let mut ace = null_mut();
        // SAFETY: GetAce returns a pointer into this object's live ACL.
        check(unsafe { GetAce(self.acl, index, &mut ace) })?;
        Ok(ace.cast::<ACE_HEADER>())
    }

    fn validate(&self, account: &str) -> io::Result<()> {
        let trusted = |sid: &str| {
            sid == account || matches!(sid, "S-1-5-18" | "S-1-5-32-544") // SYSTEM or Administrators
        };
        if !trusted(&cache::sid_text(self.owner)?) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "directory owner is not the caller, SYSTEM, or Administrators",
            ));
        }
        for index in 0..self.count() {
            let ace = self.ace(index)?;
            // SAFETY: GetAce returned the header of an entry in the live ACL.
            let header = unsafe { *ace };
            if u32::from(header.AceFlags) & INHERIT_ONLY_ACE != 0 {
                continue;
            }
            match u32::from(header.AceType) {
                ACCESS_DENIED_ACE_TYPE
                | ACCESS_DENIED_CALLBACK_ACE_TYPE
                | ACCESS_DENIED_CALLBACK_OBJECT_ACE_TYPE
                | ACCESS_DENIED_OBJECT_ACE_TYPE => continue,
                ACCESS_ALLOWED_ACE_TYPE => {
                    // SAFETY: this is a live access-allowed ACE in the kernel ACL.
                    let (mask, sid) = unsafe { allow_fields(ace) };
                    if mask & !(GRANT | GENERIC_READ | GENERIC_EXECUTE) == 0
                        || trusted(&cache::sid_text(sid)?)
                    {
                        continue;
                    }
                }
                _ => {}
            }
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "directory ACL may grant write access to another account",
            ));
        }
        Ok(())
    }

    fn has_grant(&self, capability: PSID) -> io::Result<bool> {
        for index in 0..self.count() {
            let ace = self.ace(index)?;
            // SAFETY: GetAce returned the header of an entry in the live ACL.
            let header = unsafe { *ace };
            if u32::from(header.AceType) == ACCESS_ALLOWED_ACE_TYPE
                && u32::from(header.AceFlags) == INHERIT
            {
                // SAFETY: this is a live access-allowed ACE in the kernel ACL.
                let (mask, sid) = unsafe { allow_fields(ace) };
                // SAFETY: both SIDs are kept live by their owning ACL and capability.
                if mask == GRANT && unsafe { EqualSid(sid, capability) } != 0 {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn with_grant(&self, capability: PSID) -> io::Result<Vec<u32>> {
        let mut info = ACL_SIZE_INFORMATION::default();
        // SAFETY: the info class and output type match and the SID is live.
        check(unsafe {
            GetAclInformation(
                self.acl,
                std::ptr::from_mut(&mut info).cast(),
                size_of_val(&info) as u32,
                AclSizeInformation,
            )
        })?;
        let bytes = info.AclBytesInUse as usize
            + std::mem::offset_of!(ACCESS_ALLOWED_ACE, SidStart)
            + unsafe { GetLengthSid(capability) } as usize;
        let mut updated = vec![0u32; bytes.div_ceil(size_of::<u32>())];
        let acl = updated.as_mut_ptr().cast();
        // SAFETY: the aligned buffer holds bytes bytes and has space for the new ACE.
        check(unsafe { InitializeAcl(acl, bytes as u32, ACL_REVISION_DS) })?;
        let append_grant = || {
            // SAFETY: the ACL is initialized and the SID is live.
            check(unsafe {
                AddAccessAllowedAceEx(acl, ACL_REVISION_DS, INHERIT, GRANT, capability)
            })
        };
        let mut inserted = false;
        for index in 0..self.count() {
            let ace = self.ace(index)?;
            // SAFETY: GetAce returned the header of an entry in the live ACL.
            let header = unsafe { *ace };
            // Keep the existing ACE bytes and their relative order; the new
            // explicit ACE belongs before the inherited part of the list.
            if !inserted && u32::from(header.AceFlags) & INHERITED_ACE != 0 {
                append_grant()?;
                inserted = true;
            }
            // SAFETY: the source ACE is live and AceSize includes its payload.
            check(unsafe {
                AddAce(
                    acl,
                    ACL_REVISION_DS,
                    u32::MAX,
                    ace.cast(),
                    u32::from(header.AceSize),
                )
            })?;
        }
        if !inserted {
            append_grant()?;
        }
        Ok(updated)
    }
}

unsafe fn allow_fields(header: *const ACE_HEADER) -> (u32, PSID) {
    let ace = header.cast::<ACCESS_ALLOWED_ACE>();
    // SAFETY: callers select ACCESS_ALLOWED_ACE_TYPE from a kernel ACL.
    // SidStart is the beginning of the variable-length SID in this ACE.
    unsafe { ((*ace).Mask, (&raw const (*ace).SidStart).cast_mut().cast()) }
}

/// Windows answers most of these calls with "Access is denied", so the error says which
/// one it was.
fn during(step: &'static str) -> impl Fn(io::Error) -> io::Error {
    move |error| io::Error::new(error.kind(), format!("{step}: {error}"))
}

fn win32(error: u32) -> io::Result<()> {
    if error == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(error as i32))
    }
}
