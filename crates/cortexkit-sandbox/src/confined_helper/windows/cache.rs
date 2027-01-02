use super::{check, check_cancellation, wide, ConfinedHelperOptions};
use std::ffi::c_void;
use std::fs::{self, File};
use std::io::{self, Read, Seek, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Component, Path, PathBuf, Prefix};
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{
    LocalFree, ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Security::Authorization::*;
use windows_sys::Win32::Security::Cryptography::*;
use windows_sys::Win32::Security::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

const EXECUTABLE: &str = "helper.exe";

#[derive(Debug)]
pub(super) struct Image {
    pub(super) path: PathBuf,
    pub(super) directory: PathBuf,
    _file: File,
    _directory: OwnedHandle,
    _root: OwnedHandle,
    _ancestors: Vec<OwnedHandle>,
}

pub(super) fn stage(
    program: &Path,
    root: &Path,
    options: &ConfinedHelperOptions,
) -> io::Result<Image> {
    let parents =
        pin_ancestors(root, options).map_err(|error| context("pin cache ancestors", error))?;
    let user = current_user()?;
    let private = Descriptor::new(&user, false)?;
    let readable = Descriptor::new(&user, true)?;
    let root_handle =
        make_directory(root, &private).map_err(|error| context("prepare cache root", error))?;
    check_cancellation(options)?;

    // The installed executable is never opened for writing or ACL changes.
    let mut source = File::from(
        open(program, FILE_GENERIC_READ, FILE_SHARE_READ, false)
            .map_err(|error| context("open installed image", error))?,
    );
    let name = hex(&digest(&mut source, options)?);
    check_cancellation(options)?;
    let directory = root.join(&name);
    let directory_handle = make_directory(&directory, &readable)
        .map_err(|error| context("prepare digest directory", error))?;
    let path = directory.join(EXECUTABLE);
    let file = match open_cached(&path, &readable, &name, options) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            publish(&mut source, &directory, &path, &readable, options)
                .map_err(|error| context("publish staged image", error))?;
            open_cached(&path, &readable, &name, options)
                .map_err(|error| context("verify new cache entry", error))?
        }
        Err(error) => return Err(context("open existing cache entry", error)),
    };
    sweep(root, &name, &readable, options)?;
    Ok(Image {
        path,
        directory,
        _file: file,
        _directory: directory_handle,
        _root: root_handle,
        _ancestors: parents,
    })
}

fn context(operation: &str, error: io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("{operation}: {error}"))
}

pub(super) fn pin_ancestors(
    root: &Path,
    options: &ConfinedHelperOptions,
) -> io::Result<Vec<OwnedHandle>> {
    if !matches!(root.components().next(), Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        || !root.is_absolute()
        || root.parent().is_none()
        || root
            .components()
            .any(|part| matches!(part, Component::ParentDir | Component::CurDir))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "cache needs an absolute local path with an existing parent",
        ));
    }
    let mut paths: Vec<_> = root
        .ancestors()
        .skip(1)
        .filter(|path| path.has_root())
        .collect();
    paths.reverse();
    let volume = wide(paths[0].as_os_str())?;
    // SAFETY: volume is a terminated local drive root. DRIVE_FIXED is 3.
    if unsafe { GetDriveTypeW(volume.as_ptr()) } != 3 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "cache is not on a fixed local drive",
        ));
    }
    paths
        .into_iter()
        .map(|path| {
            check_cancellation(options)?;
            open(
                path,
                FILE_TRAVERSE | FILE_READ_ATTRIBUTES,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                true,
            )
        })
        .collect()
}

fn make_directory(path: &Path, expected: &Descriptor) -> io::Result<OwnedHandle> {
    let wide_path = wide(path.as_os_str())?;
    // SAFETY: path and security attributes are live for the call.
    if let Err(error) =
        check(unsafe { CreateDirectoryW(wide_path.as_ptr(), &expected.attributes()) })
    {
        if error.raw_os_error() != Some(ERROR_ALREADY_EXISTS as i32) {
            return Err(error);
        }
    }
    let handle = open(
        path,
        READ_CONTROL | FILE_TRAVERSE | FILE_READ_ATTRIBUTES,
        FILE_SHARE_READ | FILE_SHARE_WRITE,
        true,
    )?;
    expected.verify(handle.as_raw_handle())?;
    Ok(handle)
}

pub(super) fn open(
    path: &Path,
    access: u32,
    sharing: u32,
    directory: bool,
) -> io::Result<OwnedHandle> {
    let path = wide(path.as_os_str())?;
    let flags = FILE_FLAG_OPEN_REPARSE_POINT
        | if directory {
            FILE_FLAG_BACKUP_SEMANTICS
        } else {
            0
        };
    // SAFETY: the name is terminated; success transfers ownership of the handle.
    let raw = unsafe {
        CreateFileW(
            path.as_ptr(),
            access,
            sharing,
            null(),
            OPEN_EXISTING,
            flags,
            null_mut(),
        )
    };
    if raw == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut info = FILE_ATTRIBUTE_TAG_INFO::default();
    // SAFETY: the information class matches the writable struct and its size.
    check(unsafe {
        GetFileInformationByHandleEx(
            raw,
            FileAttributeTagInfo,
            (&mut info as *mut FILE_ATTRIBUTE_TAG_INFO).cast(),
            size_of_val(&info) as u32,
        )
    })?;
    if info.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || (info.FileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) != directory
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "unexpected reparse point or file type in helper path",
        ));
    }
    Ok(handle)
}

fn open_cached(
    path: &Path,
    expected: &Descriptor,
    name: &str,
    options: &ConfinedHelperOptions,
) -> io::Result<File> {
    check_cancellation(options)?;
    let mut file = File::from(open(path, FILE_GENERIC_READ, FILE_SHARE_READ, false)?);
    expected.verify(file.as_raw_handle())?;
    if hex(&digest(&mut file, options)?) != name {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "cached executable digest does not match",
        ));
    }
    Ok(file)
}

fn publish(
    source: &mut File,
    directory: &Path,
    path: &Path,
    descriptor: &Descriptor,
    options: &ConfinedHelperOptions,
) -> io::Result<()> {
    check_cancellation(options)?;
    let temporary = directory.join(format!("stage-{}.tmp", random_name()?));
    let name = wide(temporary.as_os_str())?;
    let target = wide(path.as_os_str())?;
    // SAFETY: create a new file, never overwrite a path or follow an existing link.
    let raw = unsafe {
        CreateFileW(
            name.as_ptr(),
            FILE_GENERIC_WRITE | DELETE,
            0,
            &descriptor.attributes(),
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT,
            null_mut(),
        )
    };
    if raw == INVALID_HANDLE_VALUE {
        return Err(context(
            "create temporary image",
            io::Error::last_os_error(),
        ));
    }
    let mut file = File::from(unsafe { OwnedHandle::from_raw_handle(raw) });
    let moved = copy(source, &mut file, options)
        .and_then(|()| file.flush())
        .map_err(|error| context("write temporary image", error))
        .and_then(|()| check_cancellation(options))
        .and_then(|()| publish_name(file.as_raw_handle(), &target));
    if let Err(error) = moved {
        // Mark the failed copy for deletion while we still hold the exclusive
        // handle, so another reader cannot prevent deletion after it closes.
        let deleted = mark_for_deletion(file.as_raw_handle());
        drop(file);
        if deleted.is_err() {
            let _ = fs::remove_file(temporary);
        }
        if !matches!(error.raw_os_error(), Some(code) if code == ERROR_ALREADY_EXISTS as i32 || code == ERROR_FILE_EXISTS as i32)
        {
            return Err(context("publish temporary image", error));
        }
    }
    Ok(())
}

fn copy(source: &mut File, file: &mut File, options: &ConfinedHelperOptions) -> io::Result<()> {
    source.rewind()?;
    let mut buffer = [0; 65536];
    loop {
        check_cancellation(options)?;
        let bytes = source.read(&mut buffer)?;
        if bytes == 0 {
            return Ok(());
        }
        check_cancellation(options)?;
        file.write_all(&buffer[..bytes])?;
        #[cfg(test)]
        super::super::start_tests::after_cache_chunk();
    }
}

fn publish_name(file: HANDLE, target: &[u16]) -> io::Result<()> {
    let name_bytes = size_of_val(target);
    let capacity = size_of::<FILE_RENAME_INFO>() + name_bytes;
    let mut storage = vec![0usize; capacity.div_ceil(size_of::<usize>())];
    let info = storage.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    // SAFETY: the aligned buffer holds the header and the full target name.
    // Keep the source handle open through the rename, so a scanner cannot
    // acquire an incompatible handle in the interval between closing and moving it.
    unsafe {
        (*info).FileNameLength = (name_bytes - size_of::<u16>()) as u32;
        std::ptr::copy_nonoverlapping(
            target.as_ptr(),
            std::ptr::addr_of_mut!((*info).FileName).cast::<u16>(),
            target.len(),
        );
        // The zeroed ReplaceIfExists flag leaves a racing creator's copy intact.
        check(SetFileInformationByHandle(
            file,
            FileRenameInfo,
            info.cast(),
            capacity as u32,
        ))
    }
}

fn sweep(
    root: &Path,
    current: &str,
    descriptor: &Descriptor,
    options: &ConfinedHelperOptions,
) -> io::Result<()> {
    let Ok(entries) = fs::read_dir(root) else {
        return Ok(());
    };
    for entry in entries.flatten() {
        check_cancellation(options)?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name == current
            || name.len() != 64
            || !name
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        {
            continue;
        }
        let path = entry.path();
        // DELETE is incompatible with a running helper's directory pin. Keep
        // this handle while removing only cache-owned names (never recurse).
        let Ok(handle) = open(
            &path,
            DELETE | READ_CONTROL | FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            true,
        ) else {
            continue;
        };
        if descriptor.verify(handle.as_raw_handle()).is_err() {
            continue;
        }
        if let Ok(files) = fs::read_dir(&path) {
            for entry in files.flatten() {
                check_cancellation(options)?;
                let file = entry.file_name();
                if file == EXECUTABLE
                    || file.to_str().is_some_and(|name| {
                        name.strip_prefix("stage-")
                            .and_then(|name| name.strip_suffix(".tmp"))
                            .is_some_and(|name| {
                                name.len() == 32
                                    && name.bytes().all(|byte| byte.is_ascii_hexdigit())
                            })
                    })
                {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
        let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
        // SAFETY: handle refers to the verified directory. Windows refuses to
        // delete it if there are entries we did not remove.
        unsafe {
            SetFileInformationByHandle(
                handle.as_raw_handle(),
                FileDispositionInfo,
                std::ptr::from_ref(&disposition).cast(),
                size_of_val(&disposition) as u32,
            )
        };
    }
    Ok(())
}

struct Descriptor(*mut c_void);

impl Descriptor {
    fn new(user: &str, readable: bool) -> io::Result<Self> {
        // The OWNER RIGHTS entry replaces the owner's implicit permission to
        // change the access list. The caller's explicit full access still permits
        // maintenance; the restricted AppContainer pass can grant only read/execute.
        let lpac = if readable {
            "(A;;FRFX;;;S-1-15-2-2)"
        } else {
            ""
        };
        let sddl: Vec<_> = format!("O:{user}D:P(A;;FA;;;{user})(A;;RC;;;OW){lpac}")
            .encode_utf16()
            .chain([0])
            .collect();
        let mut descriptor = null_mut();
        // SAFETY: the string is terminated and the output is LocalFree-owned.
        check(unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut(),
            )
        })?;
        Ok(Self(descriptor))
    }

    fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0,
            bInheritHandle: 0,
        }
    }

    fn verify(&self, handle: HANDLE) -> io::Result<()> {
        let mut raw = null_mut();
        let (mut owner, mut acl) = (null_mut(), null_mut());
        // SAFETY: these are writable output pointers. The returned descriptor
        // owns the returned owner SID and ACL.
        let result = unsafe {
            GetSecurityInfo(
                handle,
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                &mut owner,
                null_mut(),
                &mut acl,
                null_mut(),
                &mut raw,
            )
        };
        if result != 0 {
            return Err(io::Error::from_raw_os_error(result as i32));
        }
        let actual = Descriptor(raw);
        let (mut expected_owner, mut expected_acl) = (null_mut(), null_mut());
        let (mut ignored, mut present, mut control, mut revision) = (0, 0, 0, 0);
        // SAFETY: both descriptors and their interior pointers remain live.
        unsafe {
            check(GetSecurityDescriptorOwner(
                self.0,
                &mut expected_owner,
                &mut ignored,
            ))?;
            check(GetSecurityDescriptorDacl(
                self.0,
                &mut present,
                &mut expected_acl,
                &mut ignored,
            ))?;
            check(GetSecurityDescriptorControl(
                actual.0,
                &mut control,
                &mut revision,
            ))?;
            if owner.is_null()
                || acl.is_null()
                || control & SE_DACL_PROTECTED == 0
                || EqualSid(owner, expected_owner) == 0
                || !same_aces(acl, expected_acl)?
            {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "cache needs the current user's protected owner-only ACL",
                ));
            }
        }
        Ok(())
    }
}

impl Drop for Descriptor {
    fn drop(&mut self) {
        // SAFETY: SDDL conversion and GetSecurityInfo allocate using LocalAlloc.
        unsafe { LocalFree(self.0) };
    }
}

unsafe fn same_aces(actual: *const ACL, expected: *const ACL) -> io::Result<bool> {
    // Both ACLs were returned by Win32. Compare the ACE bytes, not unused space
    // at the end of the ACL allocation, and reject any additional ACEs.
    unsafe {
        if (*actual).AceCount != (*expected).AceCount {
            return Ok(false);
        }
        for index in 0..u32::from((*expected).AceCount) {
            let (mut left, mut right) = (null_mut(), null_mut());
            check(GetAce(actual, index, &mut left))?;
            check(GetAce(expected, index, &mut right))?;
            let (left_size, right_size) = (
                (*left.cast::<ACE_HEADER>()).AceSize,
                (*right.cast::<ACE_HEADER>()).AceSize,
            );
            if left_size != right_size
                || std::slice::from_raw_parts(left.cast::<u8>(), usize::from(left_size))
                    != std::slice::from_raw_parts(right.cast::<u8>(), usize::from(right_size))
            {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

pub(super) fn current_user() -> io::Result<String> {
    let mut raw = null_mut();
    // SAFETY: the process pseudohandle is valid; raw receives a token handle.
    check(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) })?;
    let token = unsafe { OwnedHandle::from_raw_handle(raw) };
    let user = token_information(&token, TokenUser, size_of::<TOKEN_USER>())?;
    let sid = unsafe { (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    sid_text(sid)
}

pub(super) fn token_information(
    token: &OwnedHandle,
    class: TOKEN_INFORMATION_CLASS,
    minimum: usize,
) -> io::Result<Vec<usize>> {
    let mut bytes = 0;
    // SAFETY: the null buffer requests the required size.
    unsafe { GetTokenInformation(token.as_raw_handle(), class, null_mut(), 0, &mut bytes) };
    if (bytes as usize) < minimum {
        return Err(io::Error::last_os_error());
    }
    let mut user = vec![0usize; (bytes as usize).div_ceil(size_of::<usize>())];
    // SAFETY: the aligned buffer holds the TOKEN_USER and its associated SID.
    check(unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            class,
            user.as_mut_ptr().cast(),
            bytes,
            &mut bytes,
        )
    })?;
    Ok(user)
}

pub(super) fn sid_text(sid: PSID) -> io::Result<String> {
    let mut string = null_mut();
    // SAFETY: the SID is in the token information buffer, and the API returns
    // a terminated LocalFree-owned string.
    unsafe {
        check(ConvertSidToStringSidW(sid, &mut string))?;
        let mut len = 0;
        while *string.add(len) != 0 {
            len += 1;
        }
        let result = String::from_utf16(std::slice::from_raw_parts(string, len));
        LocalFree(string.cast());
        result.map_err(io::Error::other)
    }
}

pub(super) fn make_marker(path: &Path) -> io::Result<OwnedHandle> {
    let descriptor = Descriptor::new(&current_user()?, false)?;
    let path = wide(path.as_os_str())?;
    // SAFETY: the path and attributes are valid. Create an exclusive, private
    // file that no other launcher can open for deletion while it is leased.
    let raw = unsafe {
        CreateFileW(
            path.as_ptr(),
            FILE_GENERIC_READ | DELETE,
            0,
            &descriptor.attributes(),
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT,
            null_mut(),
        )
    };
    if raw == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}

pub(super) fn open_stale_marker(path: &Path) -> io::Result<OwnedHandle> {
    let expected = Descriptor::new(&current_user()?, false)?;
    let handle = open(path, FILE_GENERIC_READ | DELETE, 0, false)?;
    expected.verify(handle.as_raw_handle())?;
    Ok(handle)
}

pub(super) fn remove_marker(handle: &OwnedHandle) {
    let _ = mark_for_deletion(handle.as_raw_handle());
}

fn mark_for_deletion(handle: HANDLE) -> io::Result<()> {
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: this live handle has delete access to the marker itself.
    check(unsafe {
        SetFileInformationByHandle(
            handle,
            FileDispositionInfo,
            std::ptr::from_ref(&disposition).cast(),
            size_of_val(&disposition) as u32,
        )
    })
}

struct Hash(BCRYPT_HASH_HANDLE);

impl Drop for Hash {
    fn drop(&mut self) {
        // SAFETY: only digest constructs a live BCrypt hash handle.
        unsafe { BCryptDestroyHash(self.0) };
    }
}

fn digest(file: &mut File, options: &ConfinedHelperOptions) -> io::Result<[u8; 32]> {
    let mut raw = null_mut();
    // SAFETY: the SHA-256 pseudohandle uses an internally allocated hash buffer.
    ntstatus(unsafe {
        BCryptCreateHash(
            BCRYPT_SHA256_ALG_HANDLE,
            &mut raw,
            null_mut(),
            0,
            null(),
            0,
            0,
        )
    })?;
    let hash = Hash(raw);
    let mut buffer = [0; 65536];
    loop {
        check_cancellation(options)?;
        let bytes = file.read(&mut buffer)?;
        if bytes == 0 {
            break;
        }
        // SAFETY: exactly bytes bytes were read into the buffer.
        ntstatus(unsafe { BCryptHashData(hash.0, buffer.as_ptr(), bytes as u32, 0) })?;
    }
    let mut output = [0; 32];
    // SAFETY: the output buffer is the size of a SHA-256 digest.
    ntstatus(unsafe { BCryptFinishHash(hash.0, output.as_mut_ptr(), output.len() as u32, 0) })?;
    Ok(output)
}

pub(super) fn random_name() -> io::Result<String> {
    let mut bytes = [0; 16];
    // SAFETY: the system RNG fills the live buffer; no provider handle is needed.
    ntstatus(unsafe {
        BCryptGenRandom(
            null_mut(),
            bytes.as_mut_ptr(),
            bytes.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    })?;
    Ok(hex(&bytes))
}

pub(super) fn ntstatus(status: i32) -> io::Result<()> {
    if status < 0 {
        Err(io::Error::other(format!("CNG status {status:#x}")))
    } else {
        Ok(())
    }
}

pub(super) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(output, "{byte:02x}").unwrap();
    }
    output
}
