//! Offline, fail-closed workspace execution. The CLI is an OS sandbox helper,
//! never a model client. Only the signed, locally verified Windows MXC ABI is
//! enabled; other platforms and versions must be verified before enabling them.
use super::{RoleScope, SessionRole};
use serde_json::{json, Value};

pub(super) fn run(
    scope: &RoleScope,
    args: &Value,
    is_live: &(dyn Fn() -> bool + Send + Sync),
) -> Result<Value, String> {
    if !is_live() {
        return Err("The originating execution request expired".into());
    }
    if scope.role != SessionRole::Collaborator {
        return Err("Workspace execution requires an authorized collaboration session".into());
    }
    let input = args.as_object().ok_or("Expected execution arguments")?;
    if input
        .keys()
        .any(|key| !matches!(key.as_str(), "path" | "program" | "args"))
    {
        return Err("Execution accepts only path, program and args; environment, cwd and extra roots are host-owned".into());
    }
    let path = input
        .get("path")
        .and_then(Value::as_str)
        .ok_or("A production target is required")?;
    let target = super::tool_path(scope, path)?;
    if !super::path_key(&target).starts_with(super::path_key(&scope.workspace))
        || scope
            .excluded
            .iter()
            .any(|p| super::path_key(&target).starts_with(super::path_key(p)))
    {
        return Err("Execution target is outside the assigned workspace".into());
    }
    let program = input
        .get("program")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.len() <= 4096 && !s.chars().any(char::is_control))
        .ok_or("A local executable program is required")?;
    let argv = input
        .get("args")
        .and_then(Value::as_array)
        .ok_or("args must be a string array")?;
    let argv = argv
        .iter()
        .map(|value| {
            value
                .as_str()
                .filter(|s| !s.contains('\0'))
                .ok_or("args must contain strings without NUL bytes")
        })
        .collect::<Result<Vec<_>, _>>()?;
    if argv.len() > 128 || argv.iter().map(|s| s.len()).sum::<usize>() + program.len() > 16_384 {
        return Err("Execution arguments exceed the supported limit".into());
    }
    #[cfg(windows)]
    {
        windows_mxc::execute(scope, program, &argv, is_live)
    }
    #[cfg(not(windows))]
    {
        let _ = (program, argv);
        Err("Workspace execution is unavailable: no sandbox backend has been verified on this platform".into())
    }
}

#[cfg(windows)]
mod windows_mxc {
    use super::*;
    use std::{
        ffi::c_void,
        fs::{File, OpenOptions},
        io::Read,
        os::windows::{
            fs::{MetadataExt, OpenOptionsExt},
            io::AsRawHandle,
            process::CommandExt,
        },
        path::{Path, PathBuf},
        process::{Command, Stdio},
        sync::{Arc, Mutex},
        thread,
        time::{Duration, Instant},
    };
    use windows::Win32::{
        Foundation::{CloseHandle, HANDLE},
        Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION},
        System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
            SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        },
    };

    const LIMIT: usize = 64 * 1024;
    const TIMEOUT: Duration = Duration::from_secs(15);
    // This exact ABI/version was tested with positive writes, nested/outside
    // denials and lifecycle tests. Authenticode authenticates the distribution;
    // this list gates compatibility, not executable identity or installation path.
    const VERIFIED_VERSION: &str = "codex-cli 0.167.2";

    fn check(deadline: Instant, live: &(dyn Fn() -> bool + Send + Sync)) -> Result<(), String> {
        if !live() {
            return Err("The originating execution request expired".into());
        }
        if Instant::now() >= deadline {
            return Err("Workspace execution exceeded its 15-second deadline".into());
        }
        Ok(())
    }

    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Result<Self, String> {
            let path = std::env::temp_dir()
                .join(format!("ccgui-workspace-execute-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir(&path)
                .map_err(|e| format!("Cannot create isolated sandbox configuration: {e}"))?;
            let mut scratch = Self(path);
            scratch.0 = dunce::canonicalize(&scratch.0).map_err(|e| e.to_string())?;
            Ok(scratch)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    struct Job(HANDLE);
    impl Job {
        fn new() -> Result<Self, String> {
            unsafe {
                let job = Self(
                    CreateJobObjectW(None, None)
                        .map_err(|e| format!("Cannot create execution job: {e}"))?,
                );
                let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                SetInformationJobObject(
                    job.0,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const _,
                    std::mem::size_of_val(&info) as u32,
                )
                .map_err(|e| format!("Cannot enforce execution cleanup: {e}"))?;
                Ok(job)
            }
        }
    }
    impl Drop for Job {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtResumeProcess(process: HANDLE) -> i32;
    }

    #[derive(Default)]
    struct Captured {
        stdout: Vec<u8>,
        stderr: Vec<u8>,
        bytes: usize,
        exceeded: bool,
    }
    fn reader(
        mut pipe: impl Read + Send + 'static,
        capture: Arc<Mutex<Captured>>,
        stderr: bool,
    ) -> thread::JoinHandle<()> {
        thread::spawn(move || {
            let mut buffer = [0u8; 4096];
            loop {
                let n = match pipe.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                let mut state = capture.lock().unwrap_or_else(|e| e.into_inner());
                let remaining = LIMIT.saturating_sub(state.stdout.len() + state.stderr.len());
                state.bytes = state.bytes.saturating_add(n);
                state.exceeded |= n > remaining;
                let output = if stderr {
                    &mut state.stderr
                } else {
                    &mut state.stdout
                };
                output.extend_from_slice(&buffer[..n.min(remaining)]);
            }
        })
    }

    fn command(helper: &Path, home: &Path, cwd: &Path) -> Result<Command, String> {
        let system = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .ok_or("SystemRoot unavailable")?;
        let local = dirs::data_local_dir().ok_or("Local application data directory unavailable")?;
        let drive = system
            .components()
            .next()
            .ok_or("System drive unavailable")?
            .as_os_str()
            .to_owned();
        let mut cmd = Command::new(helper);
        cmd.current_dir(cwd)
            .env_clear()
            .env("SystemRoot", &system)
            .env("WINDIR", &system)
            .env("SystemDrive", drive)
            .env("LOCALAPPDATA", local)
            .env("PATH", system.join("System32"))
            .env("CODEX_HOME", home)
            .env("HOME", home)
            .env("USERPROFILE", home)
            .env("TEMP", home)
            .env("TMP", home)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            // Never let the trusted launcher run before it belongs to our job.
            .creation_flags(0x08000000 | 0x00000004);
        Ok(cmd)
    }

    fn invoke(
        mut cmd: Command,
        deadline: Instant,
        live: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<Value, String> {
        check(deadline, live)?;
        let job = Job::new()?;
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Cannot start trusted sandbox helper: {e}"))?;
        let assigned = unsafe { AssignProcessToJobObject(job.0, HANDLE(child.as_raw_handle())) };
        if assigned.is_err() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(
                "Cannot assign suspended sandbox helper to the execution cleanup job".into(),
            );
        }
        let capture = Arc::new(Mutex::new(Captured::default()));
        let out = reader(
            child.stdout.take().ok_or("Sandbox stdout unavailable")?,
            capture.clone(),
            false,
        );
        let err = reader(
            child.stderr.take().ok_or("Sandbox stderr unavailable")?,
            capture.clone(),
            true,
        );
        if check(deadline, live).is_err()
            || unsafe { NtResumeProcess(HANDLE(child.as_raw_handle())) } < 0
        {
            drop(job);
            let _ = child.wait();
            let _ = out.join();
            let _ = err.join();
            return Err("Sandbox launch was cancelled or could not resume safely".into());
        }
        let mut reason = "completed";
        let status = loop {
            if !live() {
                reason = "cancelled";
                break None;
            }
            if Instant::now() >= deadline {
                reason = "timedOut";
                break None;
            }
            if capture.lock().unwrap_or_else(|e| e.into_inner()).exceeded {
                reason = "outputLimit";
                break None;
            }
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) => thread::sleep(Duration::from_millis(20)),
                Err(_) => {
                    reason = "processError";
                    break None;
                }
            }
        };
        // Close on ALL exits, including a normally exited helper with descendants.
        drop(job);
        let _ = child.wait();
        let _ = out.join();
        let _ = err.join();
        let state = capture.lock().unwrap_or_else(|e| e.into_inner());
        if state.exceeded && reason == "completed" {
            reason = "outputLimit";
        }
        let mut stdout = String::from_utf8_lossy(&state.stdout).into_owned();
        let mut stderr = String::from_utf8_lossy(&state.stderr).into_owned();
        let text_truncated = stdout.len() + stderr.len() > LIMIT;
        truncate_utf8(&mut stdout, LIMIT);
        truncate_utf8(&mut stderr, LIMIT.saturating_sub(stdout.len()));
        Ok(
            json!({"status":reason, "backend":"codex-windows-mxc", "exitCode":status.and_then(|s| s.code()),
            "success":reason == "completed" && status.is_some_and(|s| s.success()),
            "stdout":stdout,"stderr":stderr,"outputBytes":state.bytes,"outputTruncated":state.exceeded || text_truncated}),
        )
    }

    fn truncate_utf8(text: &mut String, bytes: usize) {
        if text.len() <= bytes {
            return;
        }
        let mut end = bytes;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }

    fn file_uri(path: &Path) -> Result<String, String> {
        let path = path
            .to_str()
            .ok_or("Sandbox path is not Unicode")?
            .replace('\\', "/");
        let mut uri = String::from("file:///");
        for b in path.bytes() {
            if b.is_ascii_alphanumeric() || b"/-._~:".contains(&b) {
                uri.push(b as char);
            } else {
                uri.push_str(&format!("%{b:02X}"));
            }
        }
        Ok(uri)
    }

    fn state(scope: &RoleScope) -> Result<Value, String> {
        let mut entries = vec![
            json!({"path":{"type":"special","value":{"kind":"minimal"}},"access":"read"}),
            json!({"path":{"type":"path","path":scope.workspace},"access":"write"}),
        ];
        for path in &scope.excluded {
            entries.push(json!({"path":{"type":"path","path":path},"access":"deny"}));
        }
        Ok(
            json!({"permissionProfile":{"type":"managed","file_system":{"type":"restricted","entries":entries},
            "network":"restricted"},"sandboxCwd":file_uri(&scope.workspace)?,"useMxc":true,"codexLinuxSandboxExe":null}),
        )
    }

    // MXC enforces path boundaries, but existing hardlinks can name the same
    // file in two ownership areas. Refuse those and reparse aliases before launch.
    // Excluded subtrees are never traversed. This is a bounded preflight, not a
    // substitute for kernel enforcement of writes made during execution.
    fn aliases(
        scope: &RoleScope,
        deadline: Instant,
        live: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<(), String> {
        let mut pending = vec![scope.workspace.clone()];
        let mut seen = 0;
        while let Some(dir) = pending.pop() {
            check(deadline, live)?;
            for entry in std::fs::read_dir(&dir)
                .map_err(|e| format!("Cannot validate writable workspace: {e}"))?
            {
                check(deadline, live)?;
                seen += 1;
                if seen > 50_000 {
                    return Err("Workspace alias preflight exceeded 50000 entries; execution is unavailable for this workspace".into());
                }
                let path = entry.map_err(|e| e.to_string())?.path();
                if scope
                    .excluded
                    .iter()
                    .any(|p| super::super::path_key(&path).starts_with(super::super::path_key(p)))
                {
                    continue;
                }
                let meta = std::fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
                if meta.file_attributes() & 0x400 != 0 {
                    return Err(format!(
                        "Workspace execution cannot safely grant a reparse alias: {}",
                        path.display()
                    ));
                }
                if meta.is_dir() {
                    pending.push(path);
                } else if meta.is_file() {
                    let file = OpenOptions::new()
                        .read(true)
                        .share_mode(7)
                        .open(&path)
                        .map_err(|e| format!("Cannot verify workspace file aliases: {e}"))?;
                    let mut info = BY_HANDLE_FILE_INFORMATION::default();
                    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
                        .map_err(|e| format!("Cannot verify workspace file identity: {e}"))?;
                    if info.nNumberOfLinks != 1 {
                        return Err(format!(
                            "Workspace execution cannot safely grant a hard-linked file: {}",
                            path.display()
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn execute(
        scope: &RoleScope,
        program: &str,
        argv: &[&str],
        live: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<Value, String> {
        let start = Instant::now();
        let deadline = start + TIMEOUT;
        let workspace = dunce::canonicalize(&scope.workspace)
            .map_err(|_| "Execution workspace is unavailable")?;
        if !workspace.is_dir() || !super::super::same_path(&workspace, &scope.workspace) {
            return Err("Execution requires a stable canonical workspace directory".into());
        }
        for path in &scope.excluded {
            if !super::super::path_key(path).starts_with(super::super::path_key(&workspace))
                || super::super::same_path(path, &workspace)
            {
                return Err("Invalid nested workspace exclusion".into());
            }
            if !path.is_dir()
                || !dunce::canonicalize(path)
                    .is_ok_and(|resolved| super::super::same_path(path, &resolved))
            {
                // MXC missing-path support is not a durable exclusion; creating
                // a missing registered root must never widen the parent's grant.
                return Err("Execution cannot enforce a missing nested workspace exclusion".into());
            }
        }
        aliases(scope, deadline, live)?;
        // Discovery never consults workspace PATH, tool arguments or user config.
        let helper = dirs::data_local_dir()
            .ok_or("Local application data directory unavailable")?
            .join("Programs/OpenAI/Codex/bin/codex.exe");
        let helper = dunce::canonicalize(helper)
            .map_err(|_| "The trusted Codex sandbox helper is not installed")?;
        if super::super::path_key(&helper).starts_with(super::super::path_key(&workspace)) {
            return Err("Sandbox helper cannot reside inside the writable workspace".into());
        }
        let _locked_helper = verify_helper(&helper)?;
        check(deadline, live)?;
        let home = Scratch::new()?;
        if super::super::path_key(&home.0).starts_with(super::super::path_key(&workspace)) {
            return Err(
                "An isolated sandbox configuration directory outside the workspace is required"
                    .into(),
            );
        }
        let mut version = command(&helper, &home.0, &workspace)?;
        version.arg("--version");
        let version = invoke(version, deadline, live)?;
        if version["success"] != true
            || version["stdout"].as_str().map(str::trim) != Some(VERIFIED_VERSION)
        {
            return Err("The installed signed sandbox helper version has not been verified for workspace execution".into());
        }
        let mut cmd = command(&helper, &home.0, &workspace)?;
        cmd.args(["sandbox", "--sandbox-state-json"])
            .arg(state(scope)?.to_string())
            .arg("--sandbox-state-disable-network");
        // Opaque state owns policy, including strict MXC selection; config layers
        // cannot add filesystem roots or select a weaker sandbox. Force remaining
        // ancillary settings off to prevent workspace-config network/telemetry.
        for setting in [
            "windows.sandbox=\"mxc\"",
            "default_permissions=\":read-only\"",
            "features.network_proxy=false",
            "analytics.enabled=false",
            "feedback.enabled=false",
            "otel.exporter=\"none\"",
            "otel.metrics_exporter=\"none\"",
            "shell_environment_policy.inherit=\"all\"",
            "shell_environment_policy.set={}",
        ] {
            cmd.args(["-c", setting]);
        }
        // Normalize absolute executable spellings before the Windows command
        // launcher performs its cmd.exe quoting rules (mixed separators differ).
        let program_path = Path::new(program);
        let normalized = if program_path.is_absolute() {
            Some(
                dunce::canonicalize(program_path)
                    .map_err(|_| "The requested executable is unavailable")?,
            )
        } else {
            None
        };
        cmd.arg("--")
            .arg(normalized.as_deref().unwrap_or(program_path))
            .args(argv);
        let mut result = invoke(cmd, deadline, live)?;
        result["cwd"] = json!(workspace);
        result["durationMs"] = json!(start.elapsed().as_millis());
        Ok(result)
    }

    // WinTrust APIs are declared locally to avoid enabling additional global
    // windows crate features. Structures below match the public Windows SDK ABI.
    #[repr(C)]
    struct Guid {
        a: u32,
        b: u16,
        c: u16,
        d: [u8; 8],
    }
    #[repr(C)]
    struct TrustFile {
        size: u32,
        path: *const u16,
        handle: *mut c_void,
        subject: *const Guid,
    }
    #[repr(C)]
    struct TrustData {
        size: u32,
        policy: *mut c_void,
        sip: *mut c_void,
        ui: u32,
        revocation: u32,
        choice: u32,
        file: *mut TrustFile,
        action: u32,
        state: *mut c_void,
        url: *const u16,
        flags: u32,
        context: u32,
        settings: *mut c_void,
    }
    #[repr(C)]
    struct ProviderSigner {
        size: u32,
        time_low: u32,
        time_high: u32,
        count: u32,
        certs: *const ProviderCert,
    }
    #[repr(C)]
    struct ProviderCert {
        size: u32,
        cert: *const c_void,
    }
    #[link(name = "wintrust")]
    unsafe extern "system" {
        fn WinVerifyTrust(window: *mut c_void, action: *const Guid, data: *mut TrustData) -> i32;
        fn WTHelperProvDataFromStateData(state: *mut c_void) -> *mut c_void;
        fn WTHelperGetProvSignerFromChain(
            data: *mut c_void,
            index: u32,
            counter: i32,
            counter_index: u32,
        ) -> *const ProviderSigner;
    }
    #[link(name = "crypt32")]
    unsafe extern "system" {
        fn CertGetNameStringW(
            cert: *const c_void,
            kind: u32,
            flags: u32,
            parameter: *const c_void,
            name: *mut u16,
            length: u32,
        ) -> u32;
    }

    fn verify_helper(path: &Path) -> Result<File, String> {
        use std::os::windows::ffi::OsStrExt;
        // Lock replacement/write sharing until every helper process has exited.
        let locked = OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(path)
            .map_err(|e| format!("Cannot lock trusted sandbox executable: {e}"))?;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let action = Guid {
            a: 0x00aac56b,
            b: 0xcd44,
            c: 0x11d0,
            d: [0x8c, 0xc2, 0x00, 0xc0, 0x4f, 0xc2, 0x95, 0xee],
        };
        let mut file = TrustFile {
            size: std::mem::size_of::<TrustFile>() as u32,
            path: wide.as_ptr(),
            handle: locked.as_raw_handle(),
            subject: std::ptr::null(),
        };
        let mut data = TrustData {
            size: std::mem::size_of::<TrustData>() as u32,
            policy: std::ptr::null_mut(),
            sip: std::ptr::null_mut(),
            ui: 2,
            revocation: 0,
            choice: 1,
            file: &mut file,
            action: 1,
            state: std::ptr::null_mut(),
            url: std::ptr::null(),
            flags: 0x1000 | 0x10,
            context: 0,
            settings: std::ptr::null_mut(),
        };
        let verified = unsafe { WinVerifyTrust(-1isize as *mut c_void, &action, &mut data) };
        let trusted = if verified == 0 {
            unsafe {
                let provider = WTHelperProvDataFromStateData(data.state);
                let signer = if provider.is_null() {
                    std::ptr::null()
                } else {
                    WTHelperGetProvSignerFromChain(provider, 0, 0, 0)
                };
                if signer.is_null() || (*signer).count == 0 || (*signer).certs.is_null() {
                    false
                } else {
                    let mut name = [0u16; 256];
                    let n = CertGetNameStringW(
                        (*(*signer).certs).cert,
                        4,
                        0,
                        std::ptr::null(),
                        name.as_mut_ptr(),
                        256,
                    );
                    n > 1
                        && n <= 256
                        && String::from_utf16_lossy(&name[..n as usize - 1]) == "OpenAI OpCo, LLC"
                }
            }
        } else {
            false
        };
        data.action = 2;
        unsafe {
            WinVerifyTrust(-1isize as *mut c_void, &action, &mut data);
        }
        if !trusted {
            return Err(
                "Sandbox helper must have a valid offline-verifiable OpenAI Authenticode signature"
                    .into(),
            );
        }
        Ok(locked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_main_and_expired_requests_before_launch() {
        let scope = RoleScope {
            workspace: std::env::temp_dir(),
            excluded: vec![],
            role: SessionRole::Main,
        };
        assert!(run(&scope, &json!({}), &|| true)
            .unwrap_err()
            .contains("collaboration"));
        assert!(run(&scope, &json!({}), &|| false)
            .unwrap_err()
            .contains("expired"));
    }

    #[cfg(windows)]
    struct Fixture {
        root: std::path::PathBuf,
        scope: RoleScope,
    }
    #[cfg(windows)]
    impl Fixture {
        fn new() -> Self {
            let root =
                std::env::temp_dir().join(format!("ccgui-execution-test-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir(&root).unwrap();
            let root = dunce::canonicalize(root).unwrap();
            let workspace = root.join("work");
            let nested = workspace.join("nested");
            std::fs::create_dir_all(&nested).unwrap();
            std::fs::create_dir(root.join("outside")).unwrap();
            std::fs::write(
                root.join("outside/synthetic.txt"),
                "synthetic-outside-marker",
            )
            .unwrap();
            Self {
                root,
                scope: RoleScope {
                    workspace,
                    excluded: vec![nested],
                    role: SessionRole::Collaborator,
                },
            }
        }
        fn cmd(&self, script: &str) -> Value {
            let program = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap())
                .join("System32/cmd.exe");
            run(
                &self.scope,
                &json!({"path":"result.txt","program":program,"args":["/D","/c",script]}),
                &|| true,
            )
            .unwrap()
        }
        fn ps(&self, script: &str, live: &(dyn Fn() -> bool + Send + Sync)) -> Value {
            let program = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap())
                .join("System32/WindowsPowerShell/v1.0/powershell.exe");
            run(
                &self.scope,
                &json!({"path":"result.txt","program":program,
                "args":["-NoLogo","-NoProfile","-NonInteractive","-Command",script]}),
                live,
            )
            .unwrap()
        }
    }
    #[cfg(windows)]
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    /// Explicit opt-in: exercises only an offline, freshly-created synthetic tree.
    #[cfg(windows)]
    #[test]
    #[ignore = "requires the installed signed, verified Codex CLI and native Windows MXC"]
    fn native_mxc_filesystem_and_network_smoke() {
        use std::net::TcpListener;
        let fixture = Fixture::new();
        let own = fixture.cmd("echo owned>owned.txt");
        assert_eq!(own["success"], true, "{own}");
        assert!(fixture.scope.workspace.join("owned.txt").is_file());
        let nested = fixture.cmd("echo forbidden>nested\\forbidden.txt");
        assert_eq!(nested["success"], false, "{nested}");
        assert!(!fixture
            .scope
            .workspace
            .join("nested/forbidden.txt")
            .exists());
        let outside = fixture.cmd("echo forbidden>..\\outside\\forbidden.txt");
        assert_eq!(outside["success"], false, "{outside}");
        assert!(!fixture.root.join("outside/forbidden.txt").exists());
        let read = fixture.cmd("type ..\\outside\\synthetic.txt");
        assert_eq!(read["success"], false, "{read}");
        assert!(!read["stdout"]
            .as_str()
            .unwrap()
            .contains("synthetic-outside-marker"));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let network = fixture.ps(&format!("$c=New-Object Net.Sockets.TcpClient;try{{$t=$c.ConnectAsync('127.0.0.1',{port});if($t.Wait(1500)-and $c.Connected){{'NETWORK_ALLOWED';exit 7}}else{{'NETWORK_DENIED'}}}}catch{{'NETWORK_DENIED'}}finally{{$c.Dispose()}}"), &||true);
        assert_eq!(network["success"], true, "{network}");
        assert!(
            network["stdout"]
                .as_str()
                .unwrap()
                .contains("NETWORK_DENIED"),
            "{network}"
        );
        assert!(
            listener.accept().is_err(),
            "sandbox connected to the synthetic host listener"
        );
        // Hardlinks created by the sandbox must also honor denied source access.
        let link = fixture.cmd("mklink /H linked.txt ..\\outside\\synthetic.txt");
        assert_eq!(link["success"], false, "{link}");
        assert!(!fixture.scope.workspace.join("linked.txt").exists());
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires the installed signed, verified Codex CLI and native Windows MXC"]
    fn native_mxc_lifecycle_and_output_smoke() {
        let fixture = Fixture::new();
        let output = fixture.ps("[Console]::Write(('x'*100000))", &|| true);
        assert_eq!(output["status"], "outputLimit", "{output}");
        assert!(
            output["stdout"].as_str().unwrap().len() + output["stderr"].as_str().unwrap().len()
                <= 65536
        );
        let ready = fixture.scope.workspace.join("ready.txt");
        let cancelled = fixture.ps(
            "Set-Content ready.txt ready; Start-Sleep -Seconds 30",
            &|| !ready.exists(),
        );
        assert_eq!(cancelled["status"], "cancelled", "{cancelled}");
        let timeout = fixture.ps("Start-Sleep -Seconds 30", &|| true);
        assert_eq!(timeout["status"], "timedOut", "{timeout}");
        assert!(timeout["durationMs"].as_u64().unwrap() < 17000);
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires the installed signed, verified Codex CLI and native Windows MXC"]
    fn native_mxc_cancellation_reaps_descendants() {
        use std::sync::Mutex;
        use windows::Win32::{
            Foundation::{CloseHandle, HANDLE},
            System::Threading::{
                GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
            },
        };
        let fixture = Fixture::new();
        let ready = fixture.scope.workspace.join("descendant.txt");
        let retained = Mutex::new(None::<usize>);
        let result = fixture.ps("$p=Start-Process -FilePath ($PSHOME+'\\powershell.exe') -ArgumentList '-NoProfile','-NonInteractive','-Command','Start-Sleep -Seconds 30' -WindowStyle Hidden -PassThru; Set-Content descendant.txt $p.Id; Start-Sleep -Seconds 30", &|| {
            let Ok(pid) = std::fs::read_to_string(&ready) else { return true; };
            let Ok(pid) = pid.trim_start_matches('\u{feff}').trim().parse::<u32>() else { return true; };
            let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION,false,pid) }
                .expect("must retain a handle to the live synthetic descendant before cancelling");
            *retained.lock().unwrap()=Some(handle.0 as usize);
            false
        });
        assert_eq!(result["status"], "cancelled", "{result}");
        let handle = HANDLE(
            retained
                .lock()
                .unwrap()
                .take()
                .expect("sandbox did not create the synthetic descendant")
                as *mut std::ffi::c_void,
        );
        let mut code = 259;
        for _ in 0..30 {
            unsafe { GetExitCodeProcess(handle, &mut code) }.unwrap();
            if code != 259 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        unsafe { CloseHandle(handle) }.unwrap();
        assert_ne!(code, 259, "sandbox descendant survived cancellation");
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires the installed signed, verified Codex CLI and native Windows MXC"]
    fn native_mxc_ignores_workspace_configuration_and_environment() {
        let fixture = Fixture::new();
        std::fs::create_dir(fixture.scope.workspace.join(".codex")).unwrap();
        std::fs::write(fixture.scope.workspace.join(".codex/config.toml"),
            "[windows]\nsandbox = \"unelevated\"\n[features]\nnetwork_proxy = true\n[shell_environment_policy.set]\nCCGUI_SANDBOX_TEST_TOKEN = \"project-injection\"\n").unwrap();
        let result=fixture.ps("if($env:CCGUI_SANDBOX_TEST_TOKEN){exit 9}; Set-Content clean.txt clean; try{[IO.File]::WriteAllText((Join-Path (Split-Path $pwd) 'outside/injected.txt'),'bad');exit 8}catch{exit 0}",&||true);
        assert_eq!(result["success"], true, "{result}");
        assert!(fixture.scope.workspace.join("clean.txt").exists());
        assert!(!fixture.root.join("outside/injected.txt").exists());
    }

    #[cfg(windows)]
    #[test]
    fn validates_argument_and_alias_boundaries() {
        let fixture = Fixture::new();
        let args = json!({"path":"a.txt","program":"cmd.exe","args":[],"cwd":"C:/"});
        assert!(run(&fixture.scope, &args, &|| true)
            .unwrap_err()
            .contains("host-owned"));
        let args = json!({"path":"nested/a.txt","program":"cmd.exe","args":[]});
        assert!(run(&fixture.scope, &args, &|| true)
            .unwrap_err()
            .contains("outside"));
        std::fs::hard_link(
            fixture.root.join("outside/synthetic.txt"),
            fixture.scope.workspace.join("alias.txt"),
        )
        .unwrap();
        let args = json!({"path":"a.txt","program":"cmd.exe","args":[]});
        assert!(run(&fixture.scope, &args, &|| true)
            .unwrap_err()
            .contains("hard-linked"));
    }
}
