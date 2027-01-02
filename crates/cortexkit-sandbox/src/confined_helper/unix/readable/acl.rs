use super::*;
use std::ffi::c_void;
use std::os::unix::ffi::OsStringExt;
use std::ptr::null_mut;

const ACL_FIRST_ENTRY: libc::c_int = 0;
const ACL_NEXT_ENTRY: libc::c_int = -1;
const ACL_EXTENDED_ALLOW: u32 = 1;
const ACL_EXTENDED_DENY: u32 = 2;
// Darwin sys/acl.h: add file, delete, add subdirectory, delete child,
// write attributes, write extended attributes, write security, change owner.
const WRITES: u64 =
    (1 << 2) | (1 << 4) | (1 << 5) | (1 << 6) | (1 << 8) | (1 << 10) | (1 << 12) | (1 << 13);

unsafe extern "C" {
    fn acl_get_fd(fd: libc::c_int) -> *mut c_void;
    fn acl_free(object: *mut c_void) -> libc::c_int;
    fn acl_get_entry(acl: *mut c_void, id: libc::c_int, entry: *mut *mut c_void) -> libc::c_int;
    fn acl_get_tag_type(entry: *mut c_void, tag: *mut u32) -> libc::c_int;
    fn acl_get_permset_mask_np(entry: *mut c_void, mask: *mut u64) -> libc::c_int;
    fn acl_get_qualifier(entry: *mut c_void) -> *mut c_void;
    fn mbr_uid_to_uuid(uid: libc::uid_t, uuid: *mut [u8; 16]) -> libc::c_int;
}

struct AclObject(*mut c_void);

impl Drop for AclObject {
    fn drop(&mut self) {
        // SAFETY: this wrapper owns a successful acl_get_* allocation.
        unsafe { acl_free(self.0) };
    }
}

pub(super) fn check(directory: &OwnedFd, caller: libc::uid_t) -> io::Result<()> {
    // Darwin ACLs can grant write access independently of the mode bits.
    // SAFETY: the directory descriptor is live.
    let acl = unsafe { acl_get_fd(directory.as_raw_fd()) };
    if acl.is_null() {
        let error = io::Error::last_os_error();
        return match error.raw_os_error() {
            Some(libc::ENOENT | libc::ENOTSUP) => Ok(()),
            _ => Err(error),
        };
    }
    let acl = AclObject(acl);
    let mut entry = null_mut();
    let mut which = ACL_FIRST_ENTRY;
    loop {
        // SAFETY: the ACL owns the entry, and the output pointer is writable.
        if unsafe { acl_get_entry(acl.0, which, &mut entry) } != 0 {
            let error = io::Error::last_os_error();
            return if error.raw_os_error() == Some(libc::EINVAL) {
                Ok(())
            } else {
                Err(error)
            };
        }
        which = ACL_NEXT_ENTRY;
        let (mut tag, mut mask) = (0, 0);
        // SAFETY: the entry is part of the live ACL; both outputs are writable.
        if unsafe { acl_get_tag_type(entry, &mut tag) } != 0
            || unsafe { acl_get_permset_mask_np(entry, &mut mask) } != 0
        {
            return Err(io::Error::last_os_error());
        }
        if tag == ACL_EXTENDED_DENY || (tag == ACL_EXTENDED_ALLOW && mask & WRITES == 0) {
            continue;
        }
        // SAFETY: an allow entry has a UUID qualifier returned as an allocation.
        let qualifier = unsafe { acl_get_qualifier(entry) };
        if qualifier.is_null() {
            return Err(io::Error::last_os_error());
        }
        let qualifier = AclObject(qualifier);
        let mut uuid = [0; 16];
        let trusted = tag == ACL_EXTENDED_ALLOW
            && [caller, 0].into_iter().any(|uid| {
                // SAFETY: the API writes one UUID; an allow entry's qualifier is a UUID.
                unsafe {
                    mbr_uid_to_uuid(uid, &mut uuid) == 0 && *qualifier.0.cast::<[u8; 16]>() == uuid
                }
            });
        if !trusted {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "directory ACL grants write access to another account",
            ));
        }
    }
}

pub(super) fn resolved_path(directory: &OwnedFd) -> io::Result<PathBuf> {
    let mut path = [0; libc::MAXPATHLEN as usize];
    // SAFETY: F_GETPATH writes a terminated path of at most MAXPATHLEN bytes.
    if unsafe { libc::fcntl(directory.as_raw_fd(), libc::F_GETPATH, path.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let path = CStr::from_bytes_until_nul(&path).map_err(io::Error::other)?;
    let path = PathBuf::from(std::ffi::OsString::from_vec(path.to_bytes().to_vec()));
    crate::launch::seatbelt::escape_path(&path).map_err(io::Error::other)?;
    Ok(path)
}
