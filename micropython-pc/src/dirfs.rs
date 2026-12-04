//! A folder on the PC as the scripts' file system (`open()`, `os`, `import`
//! of `.py` files), with the boards' flat-file rules: names of 1-40
//! characters from `A-Z a-z 0-9 . _ -`, no subfolders. A script sees the
//! folder's files (not its subfolders or other names) and can't reach
//! outside it: `/` and `..` aren't names.
//!
//! Writing works as in CPython: `open(name, 'w')` empties the file and each
//! `write()` goes to it at once (no buffer), so nothing is lost however the
//! program ends. As on the boards, one file is open for writing at a time:
//! opening another closes the first.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::PathBuf;

use micropython_rs::flatfs::{check_name, FileSystem, FsError};

/// `os.statvfs()`: the file system counts 32 KB slots (a board's file); a
/// folder reports this many free, 1 GB, not the disk's free space.
const NOMINAL_FREE_SLOTS: u32 = 32 * 1024;

struct Writing {
    token: u32,
    file: File,
}

pub struct DirFs {
    root: PathBuf,
    open: Option<Writing>,
    token: u32,
}

fn io_error(err: io::Error) -> FsError {
    match err.kind() {
        io::ErrorKind::NotFound => FsError::NotFound,
        _ => FsError::Io,
    }
}

impl DirFs {
    /// The folder must exist.
    pub fn new(root: PathBuf) -> io::Result<Self> {
        if !fs::metadata(&root)?.is_dir() {
            return Err(io::Error::new(io::ErrorKind::NotADirectory, "not a folder"));
        }
        Ok(DirFs {
            root,
            open: None,
            token: 0,
        })
    }

    /// The path of a file, for a valid name only.
    fn path(&self, name: &str) -> Result<PathBuf, FsError> {
        check_name(name)?;
        Ok(self.root.join(name))
    }

    /// Closes the file being written.
    fn finish(&mut self) -> Result<(), FsError> {
        match self.open.take() {
            Some(w) => w.file.sync_all().map_err(io_error),
            None => Ok(()),
        }
    }
}

impl FileSystem for DirFs {
    fn list(&mut self, f: &mut dyn FnMut(&str, u32)) -> Result<(), FsError> {
        let mut files = Vec::new();
        for entry in fs::read_dir(&self.root).map_err(io_error)? {
            let entry = entry.map_err(io_error)?;
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            // Only what a script could name (and files, not subfolders)
            if check_name(&name).is_err() {
                continue;
            }
            match fs::metadata(entry.path()) {
                Ok(meta) if meta.is_file() => {
                    files.push((name, meta.len().min(u32::MAX as u64) as u32));
                }
                _ => {}
            }
        }
        files.sort();
        for (name, size) in &files {
            f(name, *size);
        }
        Ok(())
    }

    fn file_size(&mut self, name: &str) -> Result<Option<u32>, FsError> {
        match fs::metadata(self.path(name)?) {
            Ok(meta) if meta.is_file() => Ok(Some(meta.len().min(u32::MAX as u64) as u32)),
            Ok(_) => Ok(None),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(io_error(e)),
        }
    }

    fn read_at(&mut self, name: &str, offset: u32, buf: &mut [u8]) -> Result<usize, FsError> {
        let mut file = File::open(self.path(name)?).map_err(io_error)?;
        file.seek(SeekFrom::Start(offset as u64))
            .map_err(io_error)?;
        let mut got = 0;
        while got < buf.len() {
            match file.read(&mut buf[got..]) {
                Ok(0) => break,
                Ok(n) => got += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(io_error(e)),
            }
        }
        Ok(got)
    }

    fn create(&mut self, name: &str, append: bool) -> Result<u32, FsError> {
        let path = self.path(name)?;
        self.finish()?;
        let file = OpenOptions::new()
            .create(true)
            .append(append)
            .write(true)
            .truncate(!append)
            .open(path)
            .map_err(io_error)?;
        self.token = self.token.wrapping_add(1).max(1);
        self.open = Some(Writing {
            token: self.token,
            file,
        });
        Ok(self.token)
    }

    fn write_file(&mut self, token: u32, data: &[u8]) -> Result<(), FsError> {
        match &mut self.open {
            Some(w) if w.token == token => w.file.write_all(data).map_err(io_error),
            _ => Err(FsError::NotOpen),
        }
    }

    fn close_file(&mut self, token: u32) -> Result<(), FsError> {
        match &self.open {
            Some(w) if w.token == token => self.finish(),
            _ => Ok(()),
        }
    }

    fn remove(&mut self, name: &str) -> Result<(), FsError> {
        let path = self.path(name)?;
        if !path.is_file() {
            return Err(FsError::NotFound);
        }
        fs::remove_file(path).map_err(io_error)
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<(), FsError> {
        let (from, to) = (self.path(from)?, self.path(to)?);
        if !from.is_file() {
            return Err(FsError::NotFound);
        }
        fs::rename(from, to).map_err(io_error)
    }

    fn usage(&mut self) -> Result<(u32, u32), FsError> {
        let mut files = 0u32;
        self.list(&mut |_, _| files += 1)?;
        Ok((files, files.saturating_add(NOMINAL_FREE_SLOTS)))
    }
}
