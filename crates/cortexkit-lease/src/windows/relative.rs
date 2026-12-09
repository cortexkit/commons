use std::{
    ffi::OsStr,
    fs::File,
    io,
    mem::{size_of, size_of_val},
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle},
    },
    ptr::{null, null_mut},
};

use windows_sys::{
    Wdk::{
        Foundation::OBJECT_ATTRIBUTES,
        Storage::FileSystem::{
            NtCreateFile, FILE_CREATE, FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE, FILE_OPEN,
            FILE_OPEN_REPARSE_POINT, FILE_SYNCHRONOUS_IO_NONALERT, NTCREATEFILE_CREATE_DISPOSITION,
            NTCREATEFILE_CREATE_OPTIONS,
        },
    },
    Win32::{
        Foundation::{
            RtlNtStatusToDosError, ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER,
            ERROR_NOT_SUPPORTED, STATUS_FILE_IS_A_DIRECTORY, UNICODE_STRING,
        },
        Security::SECURITY_DESCRIPTOR,
        Storage::FileSystem::{
            FileDispositionInfo, SetFileInformationByHandle, DELETE, FILE_ATTRIBUTE_DIRECTORY,
            FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO,
            FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_TRAVERSE, SYNCHRONIZE,
        },
        System::IO::IO_STATUS_BLOCK,
    },
};

use super::{
    file_attributes, private_descriptor, set_posix_delete, OwnerAcl, User, LEASE_FILE_SHARE,
};

pub(crate) fn create_at(dir: &File, name: &OsStr, directory: bool) -> io::Result<File> {
    let name = RelativeName::new(name)?;
    let user = User::current()?;
    let mut acl = OwnerAcl::new(directory)?;
    let descriptor = private_descriptor(&mut acl, &user)?;
    // FILE_GENERIC_READ includes FILE_LIST_DIRECTORY and READ_CONTROL;
    // FILE_GENERIC_WRITE includes FILE_ADD_FILE and FILE_ADD_SUBDIRECTORY.
    let (access, options) = if directory {
        (
            FILE_GENERIC_READ | FILE_GENERIC_WRITE | FILE_TRAVERSE | DELETE,
            FILE_DIRECTORY_FILE,
        )
    } else {
        (
            FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE,
            FILE_NON_DIRECTORY_FILE,
        )
    };
    relative(dir, name, access, FILE_CREATE, options, Some(&descriptor))
}

pub(crate) fn remove_at(dir: &File, name: &OsStr) -> io::Result<()> {
    let name = RelativeName::new(name)?;
    let entry = relative(dir, name, DELETE, FILE_OPEN, 0, None)?;
    match set_posix_delete(&entry) {
        Ok(()) => return Ok(()),
        Err(error)
            if matches!(
                error.raw_os_error().map(|code| code as u32),
                Some(ERROR_INVALID_FUNCTION | ERROR_INVALID_PARAMETER | ERROR_NOT_SUPPORTED)
            ) => {}
        Err(error) => return Err(error),
    }
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: entry has DELETE access and disposition is live. The fallback
    // marks the same entry for deletion without looking up its name again.
    if unsafe {
        SetFileInformationByHandle(
            entry.as_raw_handle(),
            FileDispositionInfo,
            (&disposition as *const FILE_DISPOSITION_INFO).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

struct RelativeName {
    wide: Vec<u16>,
    bytes: u16,
}

impl RelativeName {
    fn new(name: &OsStr) -> io::Result<Self> {
        let wide: Vec<u16> = name.encode_wide().collect();
        let bytes = size_of_val(wide.as_slice())
            .try_into()
            .map_err(|_| io::ErrorKind::InvalidInput)?;
        Ok(Self { wide, bytes })
    }
}

fn relative(
    dir: &File,
    mut name: RelativeName,
    access: u32,
    disposition: NTCREATEFILE_CREATE_DISPOSITION,
    options: NTCREATEFILE_CREATE_OPTIONS,
    descriptor: Option<&SECURITY_DESCRIPTOR>,
) -> io::Result<File> {
    if file_attributes(dir)? & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT)
        != FILE_ATTRIBUTE_DIRECTORY
    {
        return Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            "parent is not a directory or is a reparse point",
        ));
    }
    let mut component = UNICODE_STRING {
        Length: name.bytes,
        MaximumLength: name.bytes,
        Buffer: name.wide.as_mut_ptr(),
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: dir.as_raw_handle(),
        ObjectName: &mut component,
        Attributes: 0x40, // OBJ_CASE_INSENSITIVE, as in an ordinary Win32 open.
        SecurityDescriptor: descriptor.map_or(null(), std::ptr::from_ref),
        SecurityQualityOfService: null_mut(),
    };
    let mut status = IO_STATUS_BLOCK::default();
    let mut raw = null_mut();
    // SAFETY: dir owns the live root handle. The component, attributes, output
    // buffers and any descriptor with its ACL and owner SID are live throughout
    // the call. OPEN_REPARSE_POINT acts on a final link, not its target.
    let result = unsafe {
        NtCreateFile(
            &mut raw,
            access | SYNCHRONIZE,
            &attributes,
            &mut status,
            null(),
            FILE_ATTRIBUTE_NORMAL,
            LEASE_FILE_SHARE,
            disposition,
            options | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
            null(),
            0,
        )
    };
    if result < 0 {
        // A create-new of a file over an existing directory or junction fails
        // with STATUS_FILE_IS_A_DIRECTORY, which Win32 reports as access denied.
        // For FILE_CREATE the name is taken either way, so report it as such.
        if disposition == FILE_CREATE && result == STATUS_FILE_IS_A_DIRECTORY {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "an entry already exists at that name",
            ));
        }
        // SAFETY: The converter accepts any NTSTATUS and takes no pointers.
        return Err(io::Error::from_raw_os_error(
            unsafe { RtlNtStatusToDosError(result) } as i32,
        ));
    }
    // SAFETY: A successful NtCreateFile returned a new owned handle.
    Ok(unsafe { File::from_raw_handle(raw) })
}
