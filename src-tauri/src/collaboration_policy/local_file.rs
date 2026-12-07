//! Anchor read and replacement operations to their validated directory.
use std::{
    ffi::OsStr,
    fs::{self, File},
    io,
    path::Path,
};

#[cfg(windows)]
pub(super) struct Directory {
    path: std::path::PathBuf,
    _pins: Vec<File>,
}

#[cfg(windows)]
impl Directory {
    pub fn open(path: &Path, create: bool) -> io::Result<Self> {
        use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
        let mut pins = Vec::new();
        let mut ancestors: Vec<_> = path.ancestors().collect();
        ancestors.reverse();
        for directory in ancestors {
            let mut options = fs::OpenOptions::new();
            // FILE_READ_ATTRIBUTES, share read/write but deny rename/delete.
            // Open reparse points themselves, then reject them.
            options
                .access_mode(0x80)
                .share_mode(3)
                .custom_flags(0x0220_0000);
            let handle = match options.open(directory) {
                Err(error) if create && error.kind() == io::ErrorKind::NotFound => {
                    fs::create_dir(directory)?;
                    options.open(directory)?
                }
                result => result?,
            };
            let meta = handle.metadata()?;
            if !meta.is_dir() || meta.file_attributes() & 0x400 != 0 {
                return Err(io::Error::other("Workspace directory changed"));
            }
            pins.push(handle);
        }
        Ok(Self {
            path: path.to_owned(),
            _pins: pins,
        })
    }
    pub fn read(&self, name: &OsStr) -> io::Result<File> {
        use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(0x0020_0000)
            .open(self.path.join(name))?;
        let meta = file.metadata()?;
        if !meta.is_file() || meta.file_attributes() & 0x400 != 0 {
            return Err(io::Error::other("Expected a regular file"));
        }
        Ok(file)
    }
    pub fn names(&self) -> io::Result<Vec<String>> {
        fs::read_dir(&self.path)?.take(2049)
            .map(|entry| entry.map(|entry| entry.file_name().to_string_lossy().into_owned())).collect()
    }
    pub fn create(&self, name: &OsStr) -> io::Result<File> {
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(self.path.join(name))
    }
    pub fn replace(&self, temp: &OsStr, name: &OsStr) -> io::Result<()> {
        fs::rename(self.path.join(temp), self.path.join(name))
    }
    pub fn remove(&self, name: &OsStr) {
        let _ = fs::remove_file(self.path.join(name));
    }
}

#[cfg(unix)]
pub(super) struct Directory(rustix::fd::OwnedFd);

#[cfg(unix)]
impl Directory {
    pub fn names(&self) -> io::Result<Vec<String>> {
        // Enumerate the open directory, even if its pathname is renamed.
        let mut directory = rustix::fs::Dir::read_from(&self.0)?;
        let mut names = Vec::new();
        for entry in (&mut directory).take(2049) {
            names.push(entry?.file_name().to_string_lossy().into_owned());
        }
        Ok(names)
    }
    pub fn open(path: &Path, create: bool) -> io::Result<Self> {
        use rustix::fs::{mkdirat, open, openat, Mode, OFlags};
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW;
        let mut dir = open("/", flags, Mode::empty())?;
        for component in path.components() {
            match component {
                std::path::Component::RootDir => continue,
                std::path::Component::Normal(name) => {
                    dir = match openat(&dir, name, flags, Mode::empty()) {
                        Err(rustix::io::Errno::NOENT) if create => {
                            mkdirat(&dir, name, Mode::from_raw_mode(0o755))?;
                            openat(&dir, name, flags, Mode::empty())?
                        }
                        result => result?,
                    };
                }
                _ => return Err(io::Error::other("Expected a resolved workspace directory")),
            }
        }
        Ok(Self(dir))
    }
    pub fn read(&self, name: &OsStr) -> io::Result<File> {
        use rustix::fs::{openat, Mode, OFlags};
        let file = File::from(openat(
            &self.0,
            name,
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
            Mode::empty(),
        )?);
        if !file.metadata()?.is_file() {
            return Err(io::Error::other("Expected a regular file"));
        }
        Ok(file)
    }
    pub fn create(&self, name: &OsStr) -> io::Result<File> {
        use rustix::fs::{openat, Mode, OFlags};
        Ok(File::from(openat(
            &self.0,
            name,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC,
            Mode::from_raw_mode(0o600),
        )?))
    }
    pub fn replace(&self, temp: &OsStr, name: &OsStr) -> io::Result<()> {
        Ok(rustix::fs::renameat(&self.0, temp, &self.0, name)?)
    }
    pub fn remove(&self, name: &OsStr) {
        let _ = rustix::fs::unlinkat(&self.0, name, rustix::fs::AtFlags::empty());
    }
}
