//! A folder on the PC as the scripts' file system (`open()`, `os`, `import`
//! of `.py` files), with its subfolders: `os.mkdir`, `rmdir`, `chdir`,
//! `getcwd`, `listdir(path)`, paths like `data/log.txt` or `/lib/x.py`.
//!
//! The folder is the script's `/`: a path starting with `/` starts there,
//! others in the current folder, and `..` never climbs above it (as `/..`
//! is `/`). `os.getcwd()` is `''` there, as on a board (see `getcwd`). Names are the PC's (spaces too), but not `\`, `:` or NUL, so a
//! path can't turn into a Windows drive or another folder's.
//!
//! Writing works as in CPython: `open(name, 'w')` empties the file and each
//! `write()` goes to it at once (no buffer), so nothing is lost however the
//! program ends. As on the boards, one file is open for writing at a time:
//! opening another closes the first.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::PathBuf;

use micropython_rs::flatfs::{FileSystem, FsError};

/// `os.statvfs()`: the file system counts 32 KB slots (a board's file); a
/// folder reports this many free, 1 GB, not the disk's free space.
const NOMINAL_FREE_SLOTS: u32 = 32 * 1024;

struct Writing {
    token: u32,
    file: File,
}

pub struct DirFs {
    root: PathBuf,
    /// The current folder, as names under the root.
    cwd: Vec<String>,
    open: Option<Writing>,
    token: u32,
}

fn io_error(err: io::Error) -> FsError {
    match err.kind() {
        io::ErrorKind::NotFound => FsError::NotFound,
        io::ErrorKind::AlreadyExists => FsError::Exists,
        io::ErrorKind::DirectoryNotEmpty => FsError::NotEmpty,
        io::ErrorKind::IsADirectory => FsError::IsDir,
        io::ErrorKind::NotADirectory => FsError::NotDir,
        _ => FsError::Io,
    }
}

fn size(meta: &fs::Metadata) -> u32 {
    meta.len().min(u32::MAX as u64) as u32
}

impl DirFs {
    /// The folder must exist.
    pub fn new(root: PathBuf) -> io::Result<Self> {
        if !fs::metadata(&root)?.is_dir() {
            return Err(io::Error::new(io::ErrorKind::NotADirectory, "not a folder"));
        }
        Ok(DirFs {
            root,
            cwd: Vec::new(),
            open: None,
            token: 0,
        })
    }

    /// The names a path goes through, from the root.
    fn names(&self, path: &str) -> Result<Vec<String>, FsError> {
        let mut names = if path.starts_with('/') {
            Vec::new()
        } else {
            self.cwd.clone()
        };
        for name in path.split('/') {
            match name {
                "" | "." => {}
                ".." => {
                    names.pop();
                }
                _ if name.contains(['\\', ':', '\0']) || name.len() > 255 => {
                    return Err(FsError::BadName)
                }
                _ => names.push(name.to_string()),
            }
        }
        Ok(names)
    }

    /// Where a path is on the PC.
    fn path(&self, path: &str) -> Result<PathBuf, FsError> {
        let mut real = self.root.clone();
        real.extend(self.names(path)?);
        Ok(real)
    }

    /// Closes the file being written.
    fn finish(&mut self) -> Result<(), FsError> {
        match self.open.take() {
            Some(w) => w.file.sync_all().map_err(io_error),
            None => Ok(()),
        }
    }

    /// Writes `/` and `names` into `out`: the length.
    fn absolute(names: &[String], out: &mut [u8]) -> Result<usize, FsError> {
        let text = format!("/{}", names.join("/"));
        if text.len() > out.len() {
            return Err(FsError::BadName);
        }
        out[..text.len()].copy_from_slice(text.as_bytes());
        Ok(text.len())
    }
}

impl FileSystem for DirFs {
    /// The current folder's files.
    fn list(&mut self, f: &mut dyn FnMut(&str, u32)) -> Result<(), FsError> {
        self.list_dir(".", &mut |name, size, is_dir| {
            if !is_dir {
                f(name, size)
            }
        })
    }

    fn file_size(&mut self, name: &str) -> Result<Option<u32>, FsError> {
        match fs::metadata(self.path(name)?) {
            Ok(meta) if meta.is_dir() => Err(FsError::IsDir),
            Ok(meta) => Ok(Some(size(&meta))),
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
        if path.is_dir() {
            return Err(FsError::IsDir);
        }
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
        match fs::metadata(&path) {
            Ok(meta) if meta.is_dir() => Err(FsError::IsDir),
            Ok(_) => fs::remove_file(path).map_err(io_error),
            Err(e) => Err(io_error(e)),
        }
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<(), FsError> {
        let (from, to) = (self.path(from)?, self.path(to)?);
        if !from.exists() {
            return Err(FsError::NotFound);
        }
        if from == self.root {
            return Err(FsError::BadName);
        }
        fs::rename(from, to).map_err(io_error)
    }

    fn usage(&mut self) -> Result<(u32, u32), FsError> {
        let mut files = 0u32;
        self.list(&mut |_, _| files += 1)?;
        Ok((files, files.saturating_add(NOMINAL_FREE_SLOTS)))
    }

    fn has_dirs(&self) -> bool {
        true
    }

    fn resolve(&mut self, path: &str, out: &mut [u8]) -> Result<usize, FsError> {
        DirFs::absolute(&self.names(path)?, out)
    }

    fn list_dir(&mut self, path: &str, f: &mut dyn FnMut(&str, u32, bool)) -> Result<(), FsError> {
        let mut entries = Vec::new();
        for entry in fs::read_dir(self.path(path)?).map_err(io_error)? {
            let entry = entry.map_err(io_error)?;
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            // (a link followed: what it points to)
            if let Ok(meta) = fs::metadata(entry.path()) {
                entries.push((name, size(&meta), meta.is_dir()));
            }
        }
        entries.sort();
        for (name, size, is_dir) in &entries {
            f(name, if *is_dir { 0 } else { *size }, *is_dir);
        }
        Ok(())
    }

    fn stat(&mut self, path: &str) -> Result<Option<(bool, u32)>, FsError> {
        match fs::metadata(self.path(path)?) {
            Ok(meta) => Ok(Some((meta.is_dir(), size(&meta)))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(io_error(e)),
        }
    }

    fn mkdir(&mut self, path: &str) -> Result<(), FsError> {
        fs::create_dir(self.path(path)?).map_err(io_error)
    }

    fn rmdir(&mut self, path: &str) -> Result<(), FsError> {
        let names = self.names(path)?;
        // Not the root, nor a folder the script is in
        if names.is_empty() || self.cwd.starts_with(&names) {
            return Err(FsError::BadName);
        }
        let real = self.path(path)?;
        match fs::metadata(&real) {
            Ok(meta) if !meta.is_dir() => Err(FsError::NotDir),
            Ok(_) => fs::remove_dir(real).map_err(io_error),
            Err(e) => Err(io_error(e)),
        }
    }

    fn chdir(&mut self, path: &str) -> Result<(), FsError> {
        let names = self.names(path)?;
        let mut real = self.root.clone();
        real.extend(&names);
        match fs::metadata(real) {
            Ok(meta) if meta.is_dir() => {
                self.cwd = names;
                Ok(())
            }
            Ok(_) => Err(FsError::NotDir),
            Err(e) => Err(io_error(e)),
        }
    }

    /// `''` at the root, as a board's flat file system answers: tools
    /// that know folders only from a board with littlefs (Thonny 3.2.7: its
    /// directory mode needs set literals, which the interpreter doesn't
    /// have yet) then treat the root as a board's. Below it, `/lib`.
    fn getcwd(&mut self, out: &mut [u8]) -> Result<usize, FsError> {
        if self.cwd.is_empty() {
            return Ok(0);
        }
        DirFs::absolute(&self.cwd, out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_stay_in_the_folder() {
        let mut fs = DirFs::new(std::env::temp_dir()).unwrap();
        let mut out = [0u8; 255];
        let mut resolve = |fs: &mut DirFs, p: &str| {
            let n = fs.resolve(p, &mut out).unwrap();
            String::from_utf8(out[..n].to_vec()).unwrap()
        };
        assert_eq!(resolve(&mut fs, "a/b/../c.txt"), "/a/c.txt");
        assert_eq!(resolve(&mut fs, "../../x"), "/x");
        assert_eq!(resolve(&mut fs, "/"), "/");
        fs.cwd = vec!["lib".into()];
        assert_eq!(resolve(&mut fs, "x.py"), "/lib/x.py");
        assert_eq!(resolve(&mut fs, "/x.py"), "/x.py");
        assert_eq!(resolve(&mut fs, "./my file.txt"), "/lib/my file.txt");
        assert_eq!(fs.resolve("C:/x", &mut out), Err(FsError::BadName));
        assert_eq!(fs.resolve("a\\b", &mut out), Err(FsError::BadName));
    }
}
