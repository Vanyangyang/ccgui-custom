//! Host role guidance is additional context, not a replacement for the user's
//! instructions. A file keeps multiline guidance out of Windows command shims.
use std::io::Write;
use std::path::{Path, PathBuf};

pub(super) const STAGING_DIRECTORY: &str = "leader-role-staging";

fn stage(root: &Path, instructions: &str) -> Result<PathBuf, String> {
    if std::fs::symlink_metadata(root).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err("Leader instruction staging root must not be a symlink".into());
    }
    std::fs::create_dir_all(root).map_err(|_| "Cannot create Leader instruction staging directory")?;
    let path = root.join(format!("{}.txt", uuid::Uuid::new_v4()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&path).map_err(|_| "Cannot create Leader instruction file")?;
    if let Err(error) = file.write_all(instructions.as_bytes()) {
        drop(file);
        let _ = std::fs::remove_file(&path);
        return Err(format!("Cannot write Leader instruction file: {error}"));
    }
    Ok(path)
}

pub(super) fn append_claude(
    built: &mut super::BuiltCommand,
    instructions: &str,
) -> Result<(), String> {
    if instructions.is_empty() { return Ok(()); }
    let path = stage(&crate::paths::app_home().join(STAGING_DIRECTORY), instructions)?;
    built.command.arg("--append-system-prompt-file").arg(&path);
    built.cleanup_files.push(path);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staged_instructions_preserve_multiline_unicode_and_shell_text() {
        let root = std::env::temp_dir().join(format!("ccgui-leader-role-{}", uuid::Uuid::new_v4()));
        let text = "推进目标 🧭\n父会话：%PATH% `echo` $(id)\n保留自主判断。";
        let first = stage(&root, text).unwrap();
        let second = stage(&root, "other").unwrap();
        assert_ne!(first, second);
        assert_eq!(std::fs::read_to_string(&first).unwrap(), text);
        assert!(first.starts_with(&root));
        crate::engine::cleanup_staged_files(&[first.clone(), second.clone()]);
        assert!(!first.exists() && !second.exists());
        std::fs::remove_dir(&root).unwrap();
    }
}
