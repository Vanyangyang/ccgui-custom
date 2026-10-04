//! Select service modes before any GUI ownership or mutable startup work.
use std::ffi::OsStr;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Gui,
    HostChatMcp,
    ComputerUseMcp,
}

pub(crate) fn mode(
    args: impl IntoIterator<Item = impl AsRef<OsStr>>,
) -> Result<Mode, &'static str> {
    let (mut host, mut computer) = (false, false);
    for arg in args {
        host |= arg.as_ref() == OsStr::new("--host-chat-mcp");
        computer |= arg.as_ref() == OsStr::new("--computer-use-mcp");
    }
    match (host, computer) {
        (true, true) => Err("Conflicting MCP service modes"),
        (true, false) => Ok(Mode::HostChatMcp),
        (false, true) => Ok(Mode::ComputerUseMcp),
        _ => Ok(Mode::Gui),
    }
}

#[cfg(windows)]
pub(crate) fn show_single_instance_error(error: &str) {
    use windows::{
        core::PCWSTR,
        Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK},
    };
    let language = crate::settings::read_settings()
        .unwrap_or_default()
        .language;
    let (title, body) = error_text(&language, error);
    let title: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    let body: Vec<u16> = body.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(body.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_OK | MB_ICONERROR,
        );
    }
}

#[cfg(windows)]
pub(crate) fn withdraw_instance_marker(app: &tauri::AppHandle) -> Result<(), String> {
    use tauri::Manager;
    if let Some(marker) = app.try_state::<crate::single_instance::WindowMarker>() {
        marker.withdraw()?;
    }
    Ok(())
}

#[cfg(any(windows, test))]
fn error_text(language: &str, error: &str) -> (String, String) {
    // Shared with the frontend catalogs, even before a webview exists.
    let catalog: serde_json::Value =
        serde_json::from_str(include_str!("../../src/i18n/native-startup.json"))
            .expect("valid bundled startup translations");
    let language = if language.starts_with("en") {
        "en"
    } else {
        "zh"
    };
    let messages = &catalog[language];
    (
        messages["singleInstanceErrorTitle"]
            .as_str()
            .expect("startup title")
            .into(),
        messages["singleInstanceError"]
            .as_str()
            .expect("startup body")
            .replace("{{error}}", error),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gui_and_both_mcp_services_are_distinct_modes() {
        assert_eq!(mode(["ccgui-next.exe"]), Ok(Mode::Gui));
        assert_eq!(
            mode(["ccgui-next.exe", "--host-chat-mcp"]),
            Ok(Mode::HostChatMcp)
        );
        assert_eq!(
            mode(["ccgui-next.exe", "--computer-use-mcp"]),
            Ok(Mode::ComputerUseMcp)
        );
        assert_eq!(
            mode(["ccgui-next.exe", "--host-chat-mcp", "--computer-use-mcp"]),
            Err("Conflicting MCP service modes")
        );
        assert_eq!(
            mode(["ccgui-next.exe", "--host-chat-mcp-extra"]),
            Ok(Mode::Gui)
        );
    }

    #[test]
    fn native_failure_messages_share_both_frontend_languages() {
        for language in ["zh", "en"] {
            let (title, body) = error_text(language, "fixture: access denied");
            assert!(!title.is_empty());
            assert!(body.contains("fixture: access denied"));
            assert!(!body.contains("{{error}}"));
        }
    }

    #[cfg(windows)]
    #[test]
    fn unrelated_non_unicode_arguments_do_not_break_service_selection() {
        use std::os::windows::ffi::OsStringExt;
        let malformed = std::ffi::OsString::from_wide(&[0xd800]);
        assert_eq!(
            mode([malformed, "--host-chat-mcp".into()]),
            Ok(Mode::HostChatMcp)
        );
    }
}
