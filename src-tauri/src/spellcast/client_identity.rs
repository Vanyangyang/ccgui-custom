//! Windows kernel identity. Retained image handles deny write/delete sharing.
#![cfg(windows)]
use super::client_write::{Failure, Identity, LocalIdentity};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::Read,
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    ptr,
};
type Handle = *mut std::ffi::c_void;
#[repr(C)]
#[derive(Default)]
struct FileTime {
    low: u32,
    high: u32,
}
#[repr(C)]
#[derive(Default)]
struct FileInfo {
    attributes: u32,
    created: FileTime,
    accessed: FileTime,
    written: FileTime,
    volume: u32,
    size_high: u32,
    size_low: u32,
    links: u32,
    index_high: u32,
    index_low: u32,
}
#[repr(C)]
struct TokenUser {
    sid: Handle,
    attributes: u32,
}
#[link(name = "kernel32")]
extern "system" {
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
    fn WaitForSingleObject(handle: Handle, millis: u32) -> u32;
    fn GetProcessTimes(
        handle: Handle,
        created: *mut FileTime,
        exited: *mut FileTime,
        kernel: *mut FileTime,
        user: *mut FileTime,
    ) -> i32;
    fn QueryFullProcessImageNameW(
        handle: Handle,
        flags: u32,
        path: *mut u16,
        size: *mut u32,
    ) -> i32;
    fn GetFileInformationByHandle(handle: Handle, info: *mut FileInfo) -> i32;
    fn GetFinalPathNameByHandleW(handle: Handle, path: *mut u16, size: u32, flags: u32) -> u32;
    fn GetNamedPipeServerProcessId(pipe: Handle, pid: *mut u32) -> i32;
    fn LocalFree(memory: Handle) -> Handle;
}
#[link(name = "advapi32")]
extern "system" {
    fn OpenProcessToken(process: Handle, access: u32, token: *mut Handle) -> i32;
    fn GetTokenInformation(
        token: Handle,
        class: u32,
        info: Handle,
        size: u32,
        needed: *mut u32,
    ) -> i32;
    fn ConvertSidToStringSidW(sid: Handle, text: *mut *mut u16) -> i32;
}
fn unknown() -> Failure {
    Failure::known("identity_unknown")
}
fn owned(raw: Handle) -> Result<OwnedHandle, Failure> {
    if raw.is_null() || raw == -1isize as Handle {
        Err(unknown())
    } else {
        Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
    }
}
fn sid(process: Handle) -> Result<String, Failure> {
    let mut raw = ptr::null_mut();
    if unsafe { OpenProcessToken(process, 8, &mut raw) } == 0 {
        return Err(unknown());
    }
    let token = owned(raw)?;
    let mut size = 0;
    unsafe {
        GetTokenInformation(token.as_raw_handle(), 1, ptr::null_mut(), 0, &mut size);
    }
    if size == 0 || size > 65536 {
        return Err(unknown());
    }
    let mut buffer = vec![0u64; (size as usize + 7) / 8];
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            1,
            buffer.as_mut_ptr().cast(),
            size,
            &mut size,
        )
    } == 0
    {
        return Err(unknown());
    }
    let mut text = ptr::null_mut();
    if unsafe { ConvertSidToStringSidW((*(buffer.as_ptr().cast::<TokenUser>())).sid, &mut text) }
        == 0
    {
        return Err(unknown());
    }
    let mut len = 0;
    while len < 184 && unsafe { *text.add(len) } != 0 {
        len += 1;
    }
    let value = if len == 184 {
        Err(unknown())
    } else {
        String::from_utf16(unsafe { std::slice::from_raw_parts(text, len) }).map_err(|_| unknown())
    };
    unsafe {
        LocalFree(text.cast());
    }
    value
}
pub fn current_sid() -> Result<String, Failure> {
    let process = owned(unsafe { OpenProcess(0x1000, 0, std::process::id()) })?;
    sid(process.as_raw_handle())
}
fn birth(process: Handle) -> Result<u64, Failure> {
    // A process returning 259 can still be dead. Use the kernel signal only.
    if unsafe { WaitForSingleObject(process, 0) } != 258 {
        return Err(unknown());
    }
    let (mut created, mut exited, mut kernel, mut user) = (
        FileTime::default(),
        FileTime::default(),
        FileTime::default(),
        FileTime::default(),
    );
    if unsafe { GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user) } == 0 {
        return Err(unknown());
    }
    let value = ((created.high as u64) << 32) | created.low as u64;
    if value == 0 {
        Err(unknown())
    } else {
        Ok(value)
    }
}
fn process_path(process: Handle) -> Result<String, Failure> {
    let mut buffer = vec![0u16; 32768];
    let mut size = buffer.len() as u32;
    if unsafe { QueryFullProcessImageNameW(process, 0, buffer.as_mut_ptr(), &mut size) } == 0
        || size == 0
        || size as usize >= buffer.len()
    {
        return Err(unknown());
    }
    String::from_utf16(&buffer[..size as usize]).map_err(|_| unknown())
}
pub(crate) fn identity_from_exe(path: &Path) -> Result<Identity, Failure> {
    let (_held, identity) = image(path)?;
    Ok(identity)
}

fn image(path: &Path) -> Result<(File, Identity), Failure> {
    let path = path.to_str().ok_or_else(unknown)?;
    if !Path::new(path).is_absolute() || path.starts_with("\\\\") || path.contains('\0') {
        return Err(unknown());
    }
    // Reject junctions/symlinks in ancestors too, not only the final executable.
    for ancestor in Path::new(path).ancestors() {
        if std::fs::symlink_metadata(ancestor)
            .map_err(|_| unknown())?
            .file_attributes()
            & 0x400
            != 0
        {
            return Err(unknown());
        }
    }
    let mut file = File::options()
        .read(true)
        .share_mode(1)
        .custom_flags(0x00200000)
        .open(path)
        .map_err(|_| unknown())?;
    let metadata = file.metadata().map_err(|_| unknown())?;
    if !metadata.is_file()
        || metadata.len() > 512 * 1024 * 1024
        || metadata.file_attributes() & 0x400 != 0
    {
        return Err(unknown());
    }
    let mut info = FileInfo::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(unknown());
    }
    let mut buffer = vec![0u16; 32768];
    let size = unsafe {
        GetFinalPathNameByHandleW(
            file.as_raw_handle(),
            buffer.as_mut_ptr(),
            buffer.len() as u32,
            0,
        )
    } as usize;
    if size == 0 || size >= buffer.len() {
        return Err(unknown());
    }
    let canonical = String::from_utf16(&buffer[..size]).map_err(|_| unknown())?;
    let canonical = canonical
        .strip_prefix("\\\\?\\")
        .unwrap_or(&canonical)
        .to_string();
    if canonical.starts_with("\\\\") || !canonical.eq_ignore_ascii_case(path) {
        return Err(Failure::known("identity_changed"));
    }
    let mut hash = Sha256::new();
    let mut bytes = [0u8; 65536];
    loop {
        let count = file.read(&mut bytes).map_err(|_| unknown())?;
        if count == 0 {
            break;
        }
        hash.update(&bytes[..count]);
    }
    Ok((
        file,
        Identity {
            path: canonical,
            sha256: format!("{:x}", hash.finalize()),
            sid: current_sid()?,
            file_id: format!(
                "{:08x}-{:08x}-{:08x}",
                info.volume, info.index_high, info.index_low
            ),
        },
    ))
}
pub struct ProcessProof {
    process: OwnedHandle,
    _image: File,
    identity: Identity,
    pid: u32,
    created: u64,
}
impl ProcessProof {
    pub fn local(&self) -> LocalIdentity {
        LocalIdentity {
            identity: self.identity.clone(),
            pid: self.pid,
            birth: self.created,
        }
    }
    fn assert_live(&self) -> Result<(), Failure> {
        if birth(self.process.as_raw_handle())? != self.created
            || !process_path(self.process.as_raw_handle())?
                .eq_ignore_ascii_case(&self.identity.path)
            || sid(self.process.as_raw_handle())? != self.identity.sid
        {
            return Err(Failure::known("identity_changed"));
        }
        Ok(())
    }
}
pub fn query_process(pid: u32) -> Result<ProcessProof, Failure> {
    let process = owned(unsafe { OpenProcess(0x1000 | 0x00100000, 0, pid) })?;
    let created = birth(process.as_raw_handle())?;
    let path = process_path(process.as_raw_handle())?;
    let (file, mut identity) = image(Path::new(&path))?;
    identity.sid = sid(process.as_raw_handle())?;
    let proof = ProcessProof {
        process,
        _image: file,
        identity,
        pid,
        created,
    };
    proof.assert_live()?;
    Ok(proof)
}
pub fn verify_server(pipe: Handle, expected: &Identity) -> Result<ProcessProof, Failure> {
    let mut pid = 0;
    if unsafe { GetNamedPipeServerProcessId(pipe, &mut pid) } == 0 || pid == 0 {
        return Err(unknown());
    }
    let proof = query_process(pid)?;
    if &proof.identity != expected
        || proof.identity.sid != current_sid()?
        || !Path::new(&proof.identity.path)
            .file_name()
            .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case("spellcast.exe"))
    {
        return Err(Failure::known("identity_changed"));
    }
    Ok(proof)
}
pub async fn exchange(
    expected: &Identity,
    bytes: Vec<u8>,
    guard: &(dyn Fn() -> bool + Send + Sync),
) -> Result<Vec<u8>, Failure> {
    use tokio::{io::AsyncWriteExt, net::windows::named_pipe::ClientOptions};
    let name = format!("\\\\.\\pipe\\Spellcast.ClientWrite.v1.{}", current_sid()?);
    let pipe = ClientOptions::new()
        .security_qos_flags(0x00100000)
        .open(&name)
        .map_err(|_| Failure::known("unavailable"))?;
    let expected = expected.clone();
    let (mut pipe, server, local) = tokio::task::spawn_blocking(move || {
        let server = verify_server(pipe.as_raw_handle(), &expected)?;
        let local = query_process(std::process::id())?;
        if local.identity.sid != server.identity.sid
            || !Path::new(&local.identity.path)
                .file_name()
                .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case("ccgui-next.exe"))
        {
            return Err(unknown());
        }
        Ok::<_, Failure>((pipe, server, local))
    })
    .await
    .map_err(|_| unknown())??;
    server.assert_live()?;
    local.assert_live()?;
    if !guard() {
        return Err(Failure::known("device_unauthorized"));
    }
    pipe.write_u32_le(bytes.len() as u32)
        .await
        .map_err(|_| Failure::unknown("unavailable"))?;
    server.assert_live()?;
    local.assert_live()?;
    if !guard() {
        return Err(Failure::unknown("device_unauthorized"));
    }
    pipe.write_all(&bytes)
        .await
        .map_err(|_| Failure::unknown("unavailable"))?;
    let reply = super::client_write::read_frame(&mut pipe).await?;
    server
        .assert_live()
        .map_err(|_| Failure::unknown("identity_changed"))?;
    local
        .assert_live()
        .map_err(|_| Failure::unknown("identity_changed"))?;
    // One connection, one bounded frame. Do not wait for an extra EOF frame.
    Ok(reply)
}

fn require_native(window: &tauri::WebviewWindow) -> Result<(), String> {
    if window.label() != "main"
        || !window.is_visible().unwrap_or(false)
        || !window.is_focused().unwrap_or(false)
    {
        return Err("visible_main_window_required".into());
    }
    Ok(())
}
pub async fn pin_native_window(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
    state: tauri::State<'_, super::workbench::WorkbenchAccess>,
) -> Result<bool, String> {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
    require_native(&window)?;
    let dialog_app = app.clone();
    let dialog_window = window.clone();
    let selected = tokio::task::spawn_blocking(move || {
        let Some(file) = dialog_app.dialog().file().add_filter("Spellcast", &["exe"]).blocking_pick_file() else { return Ok(None); };
        let path = file.into_path().map_err(|_| "identity_unknown".to_string())?;
        if !path.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case("spellcast.exe")) { return Err("identity_unknown".into()); }
        let (held, identity) = image(&path).map_err(|e| e.code.to_string())?;
        let zh = crate::settings::read_settings().map(|s| s.language.starts_with("zh")).unwrap_or(true);
        let message = if zh { format!("确认 Spellcast 安装身份？\n路径：{}\nSHA-256：{}\nSID：{}\n文件 ID：{}\n\n此确认只固定安装身份，不授予写权限。请随后在 Spellcast 原生设置中批准记录/全局草稿权限，范围包含全部当前及未来项目、草稿、固定新草稿卡片和已批准网页设备，持续至撤销。执行、命令、模型及旁念不在授权范围。更新或身份变化需重新确认。", identity.path, identity.sha256, identity.sid, identity.file_id) } else { format!("Confirm Spellcast installation identity?\nPath: {}\nSHA-256: {}\nSID: {}\nFile ID: {}\n\nThis pins the installation only; it grants no writes. Then approve record/global-draft scopes in Spellcast native settings, covering all current/future projects, drafts, fixed new-draft cards and approved web devices until revoked. Execution, commands, models and Observer are excluded. Updates or identity changes require fresh confirmation.", identity.path, identity.sha256, identity.sid, identity.file_id) };
        let approved = dialog_app.dialog().message(message).parent(&dialog_window).buttons(MessageDialogButtons::OkCancel).blocking_show();
        Ok::<_, String>(approved.then_some((held, identity)))
    }).await.map_err(|_| "identity_unknown".to_string())??;
    let Some((_held, identity)) = selected else {
        return Ok(false);
    };
    require_native(&window)?;
    state
        .client_write
        .pin_native(identity)
        .map_err(|e| e.code.to_string())?;
    crate::settings::announce_settings(&app);
    Ok(true)
}

pub async fn unpin_native_window(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
    state: tauri::State<'_, super::workbench::WorkbenchAccess>,
) -> Result<bool, String> {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
    require_native(&window)?;
    let dialog_app = app.clone();
    let dialog_window = window.clone();
    let approved = tokio::task::spawn_blocking(move || {
        let zh = crate::settings::read_settings().map(|s| s.language.starts_with("zh")).unwrap_or(true);
        let message = if zh { "取消固定 Spellcast 安装身份？新的记录和法阵草稿保存将关闭；读取及待核对记录保留。这不会撤销 Spellcast 中已有的应用授权。" } else { "Remove the pinned Spellcast installation? New record and Sigil draft saves will close; reads and pending operations remain. This does not revoke an existing application grant in Spellcast." };
        dialog_app.dialog().message(message).parent(&dialog_window).buttons(MessageDialogButtons::OkCancel).blocking_show()
    }).await.map_err(|_| "identity_unknown".to_string())?;
    if !approved {
        return Ok(false);
    }
    require_native(&window)?;
    state
        .client_write
        .unpin_native()
        .map_err(|e| e.code.to_string())?;
    crate::settings::announce_settings(&app);
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::process::CommandExt;
    #[test]
    fn actual_kernel_process_stamp_and_held_image_reject_write_delete_and_unknown_pid() {
        let proof = query_process(std::process::id()).unwrap();
        proof.assert_live().unwrap();
        let local = proof.local();
        assert_eq!(local.pid, std::process::id());
        assert_eq!(local.identity.sid, current_sid().unwrap());
        assert_eq!(local.identity.sha256.len(), 64);
        assert!(local.birth > 1u64 << 53);
        assert!(query_process(0).is_err());
        // Only test-created inert bytes are targeted; never modify an installed image.
        let path =
            std::env::temp_dir().join(format!("ccgui-identity-test-{}.exe", uuid::Uuid::new_v4()));
        std::fs::write(&path, b"synthetic image, never executed").unwrap();
        let path = dunce::canonicalize(path).unwrap();
        let (held, identity) = image(&path).unwrap();
        assert!(File::options().write(true).open(&path).is_err());
        assert!(std::fs::remove_file(&path).is_err());
        assert_eq!(
            identity.sha256,
            format!("{:x}", Sha256::digest(b"synthetic image, never executed"))
        );
        drop(held);
        std::fs::remove_file(&path).unwrap();
    }

    #[tokio::test]
    async fn unique_test_pipe_uses_kernel_server_pid_and_rejects_test_image_before_any_write() {
        use tokio::{
            io::AsyncReadExt,
            net::windows::named_pipe::{ClientOptions, ServerOptions},
        };
        let name = format!(
            "\\\\.\\pipe\\CCGUI.ClientWrite.TEST.{}",
            uuid::Uuid::new_v4()
        );
        let mut server = ServerOptions::new()
            .first_pipe_instance(true)
            .reject_remote_clients(true)
            .create(&name)
            .unwrap();
        let client = ClientOptions::new()
            .security_qos_flags(0x00100000)
            .open(&name)
            .unwrap();
        server.connect().await.unwrap();
        assert!(ServerOptions::new()
            .first_pipe_instance(true)
            .create(&name)
            .is_err());
        let mut actual_pid = 0;
        assert_ne!(
            unsafe { GetNamedPipeServerProcessId(client.as_raw_handle(), &mut actual_pid) },
            0
        );
        assert_eq!(actual_pid, std::process::id());
        let actual = query_process(actual_pid).unwrap();
        // Even an exact identity cannot bypass the required Spellcast basename.
        let failure = verify_server(client.as_raw_handle(), &actual.identity)
            .err()
            .unwrap();
        assert_eq!(failure.code, "identity_changed");
        let mut changed = actual.identity.clone();
        changed.file_id.push('0');
        assert!(verify_server(client.as_raw_handle(), &changed).is_err());
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), server.read_u8())
                .await
                .is_err()
        );
        drop(client);
        drop(server);
    }

    #[test]
    fn terminated_fixture_entry() {
        if std::env::var_os("CCGUI_IDENTITY_TEST_CHILD").is_some() {
            let mut byte = [0u8; 1];
            std::io::stdin().read_exact(&mut byte).unwrap();
            std::process::exit(259);
        }
    }

    #[test]
    fn kernel_signal_rejects_terminated_child_even_when_exit_code_is_259() {
        use std::io::Write;
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "spellcast::client_identity::tests::terminated_fixture_entry",
                "--nocapture",
            ])
            .env("CCGUI_IDENTITY_TEST_CHILD", "1")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .creation_flags(0x08000000)
            .spawn()
            .unwrap();
        let proof = query_process(child.id()).unwrap();
        child.stdin.take().unwrap().write_all(&[1]).unwrap();
        assert_eq!(child.wait().unwrap().code(), Some(259));
        assert!(proof.assert_live().is_err());
    }
}
