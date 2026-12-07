//! Local directory junctions preserve native session identity without the
//! administrator privilege required by Windows symbolic links. No shell parses
//! either path. Removing the private home removes the junction, not its target.
use std::{ffi::c_void, io, os::windows::ffi::OsStrExt, path::Path};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateFileW(name: *const u16, access: u32, sharing: u32, security: *const c_void,
        creation: u32, flags: u32, template: *mut c_void) -> *mut c_void;
    fn DeviceIoControl(handle: *mut c_void, code: u32, input: *const c_void, input_size: u32,
        output: *mut c_void, output_size: u32, returned: *mut u32, overlapped: *mut c_void) -> i32;
    fn CloseHandle(handle: *mut c_void) -> i32;
}

pub(super) fn create(source: &Path, destination: &Path) -> io::Result<()> {
    let display: Vec<u16> = source.as_os_str().encode_wide().collect();
    if !source.is_absolute() || source.to_string_lossy().starts_with(r"\\") {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "Session stores must be local absolute paths"));
    }
    let substitute: Vec<u16> = r"\??\".encode_utf16().chain(display.iter().copied()).collect();
    let path_bytes = (substitute.len() + 1 + display.len() + 1) * 2;
    if path_bytes + 8 > u16::MAX as usize {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "Session store path is too long"));
    }
    let mut buffer = Vec::with_capacity(16 + path_bytes);
    buffer.extend_from_slice(&0xA0000003_u32.to_le_bytes()); // IO_REPARSE_TAG_MOUNT_POINT
    for value in [(path_bytes + 8) as u16, 0, 0, (substitute.len() * 2) as u16,
        ((substitute.len() + 1) * 2) as u16, (display.len() * 2) as u16] {
        buffer.extend_from_slice(&value.to_le_bytes());
    }
    for value in substitute.into_iter().chain([0]).chain(display).chain([0]) {
        buffer.extend_from_slice(&value.to_le_bytes());
    }
    std::fs::create_dir(destination)?;
    let path: Vec<u16> = destination.as_os_str().encode_wide().chain([0]).collect();
    // OPEN_EXISTING, GENERIC_WRITE, full sharing, and open the directory's
    // reparse point itself. The destination was just created by this process.
    let handle = unsafe { CreateFileW(path.as_ptr(), 0x40000000, 7, std::ptr::null(), 3,
        0x00200000 | 0x02000000, std::ptr::null_mut()) };
    if handle as isize == -1 {
        let error = io::Error::last_os_error();
        let _ = std::fs::remove_dir(destination);
        return Err(error);
    }
    let mut returned = 0;
    let success = unsafe { DeviceIoControl(handle, 0x000900A4, buffer.as_ptr().cast(),
        buffer.len() as u32, std::ptr::null_mut(), 0, &mut returned, std::ptr::null_mut()) };
    let error = (success == 0).then(io::Error::last_os_error);
    unsafe { CloseHandle(handle); }
    if let Some(error) = error {
        let _ = std::fs::remove_dir(destination);
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn junction_preserves_identity_and_cleanup_never_follows_it() {
        let root = std::env::temp_dir().join(format!("ccgui-role-junction-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let source = root.join("native-sessions");
        let private = root.join("private-home");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::create_dir_all(&private).unwrap();
        create(&source, &private.join("sessions")).unwrap();
        std::fs::write(private.join("sessions/kept"), "identity").unwrap();
        std::fs::remove_dir_all(&private).unwrap();
        assert_eq!(std::fs::read_to_string(source.join("kept")).unwrap(), "identity");
        std::fs::remove_dir_all(root).unwrap();
    }
}
