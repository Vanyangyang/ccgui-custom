use std::{path::PathBuf, process::Command};

/// Each case gets its own process because the validated desktop profile is
/// immutable for that process. The outer test owns cleanup after all handles close.
pub fn isolated(name: &str) -> bool {
    if std::env::var("CCGUI_OFFLINE_TEST_CASE").as_deref() == Ok(name) { return false; }
    let directory = std::env::temp_dir().join(format!("ccgui-offline-probe-{}",uuid::Uuid::new_v4()));
    std::fs::create_dir(&directory).unwrap();
    let output = Command::new(std::env::current_exe().unwrap()).args(["--exact",name,"--nocapture"])
        .env("CCGUI_OFFLINE_TEST_CASE",name).env("CCGUI_OFFLINE_TEST_DIRECTORY",&directory).output().unwrap();
    std::fs::remove_dir_all(directory).unwrap();
    assert!(output.status.success(),"fixture failed:\n{}\n{}",String::from_utf8_lossy(&output.stdout),String::from_utf8_lossy(&output.stderr));
    true
}

pub fn home() -> PathBuf { PathBuf::from(std::env::var_os("CCGUI_OFFLINE_TEST_DIRECTORY").unwrap()) }

pub fn initialize() -> PathBuf {
    let home=home();
    let profile=home.join("desktop");
    ccgui_next_lib::paths::initialize_profile(Some(&profile)).unwrap();
    ccgui_next_lib::paths::ensure_dirs().unwrap();
    assert_eq!(ccgui_next_lib::paths::app_home(),dunce::canonicalize(profile).unwrap());
    home
}
