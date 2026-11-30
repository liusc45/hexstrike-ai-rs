use std::{
    ffi::{CStr, OsStr},
    fs::{self, File},
    io::Write,
    os::{
        fd::{AsFd, BorrowedFd, OwnedFd},
        unix::ffi::OsStrExt,
    },
    path::{Component, Path, PathBuf},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use rustix::{
    fs::{AtFlags, Dir, FileType, Mode, OFlags, Stat, mkdirat, open, openat, statat, unlinkat},
    io::Errno,
};
use serde_json::{Value, json};

const MAX_FILE_SIZE: usize = 100 * 1024 * 1024;
const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ";
const ALPHANUMERIC: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";

#[derive(Clone)]
pub struct Files {
    base: PathBuf,
    root: Result<Arc<OwnedFd>, Errno>,
}

impl Files {
    pub fn new(base: PathBuf) -> Self {
        let _ = fs::create_dir_all(&base);
        let root = open(&base, dir_flags(), Mode::empty()).map(Arc::new);
        Self { base, root }
    }

    pub fn create(&self, name: &str, content: &str, _binary: bool) -> Value {
        if content.len() > MAX_FILE_SIZE {
            return failure(format!("File size exceeds {MAX_FILE_SIZE} bytes"));
        }
        match self.write(name, content, OFlags::CREATE) {
            Ok(path) => json!({"success": true, "path": path, "size": content.chars().count()}),
            Err(error) => error,
        }
    }

    pub fn modify(&self, name: &str, content: &str, append: bool) -> Value {
        let flags = if append {
            OFlags::APPEND
        } else {
            OFlags::empty()
        };
        match self.write(name, content, flags) {
            Ok(path) => json!({"success": true, "path": path}),
            Err(error) => error,
        }
    }

    fn write(&self, name: &str, content: &str, flags: OFlags) -> Result<String, Value> {
        let path = relative_path(name)?;
        let create = flags.contains(OFlags::CREATE);
        let fd = self
            .parent(&path, create)
            .and_then(|(dir, name)| {
                #[cfg(test)]
                if let Some(hook) = tests::AFTER_OPEN_PARENT.take() {
                    hook();
                }
                openat(
                    dir,
                    name,
                    flags | OFlags::WRONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
                    Mode::from_raw_mode(0o666),
                )
            })
            .map_err(|err| file_error(err, create))?;
        let mut file = File::from(fd);
        if !file.metadata().map_err(failure)?.is_file() {
            return Err(failure("File does not exist"));
        }
        if !flags.contains(OFlags::APPEND) {
            file.set_len(0).map_err(failure)?;
        }
        file.write_all(content.as_bytes()).map_err(failure)?;
        Ok(self.base.join(path).to_string_lossy().into_owned())
    }

    pub fn delete(&self, name: &str) -> Value {
        let Ok(path) = relative_path(name) else {
            return denied();
        };
        if path.file_name().is_none() {
            return denied();
        }
        match self
            .parent(&path, false)
            .and_then(|(dir, name)| remove(dir.as_fd(), name))
        {
            Ok(()) => json!({"success": true}),
            Err(err) => file_error(err, false),
        }
    }

    pub fn list(&self, directory: &str) -> Value {
        let Ok(path) = relative_path(directory) else {
            return denied();
        };
        let mut entries = match self.directory(&path, false).and_then(Dir::new) {
            Ok(entries) => entries,
            Err(Errno::LOOP) => return denied(),
            Err(_) => return failure("Directory does not exist"),
        };
        let mut files = Vec::new();
        while let Some(entry) = entries.next() {
            let Ok(entry) = entry else { continue };
            let Some(name) = entry_name(entry.file_name()) else {
                continue;
            };
            let metadata = entries
                .fd()
                .and_then(|fd| statat(fd, name, AtFlags::SYMLINK_NOFOLLOW))
                .ok();
            let is_dir = metadata
                .as_ref()
                .is_some_and(|m| file_type(m) == FileType::Directory);
            files.push(json!({
                "name": name.to_string_lossy(),
                "type": if is_dir { "directory" } else { "file" },
                "size": metadata.as_ref().filter(|_| !is_dir).map_or(0, |m| m.st_size),
                "modified": metadata.as_ref().and_then(modified).map_or_else(String::new, crate::envelope::iso),
            }));
        }
        json!({"success": true, "files": files})
    }

    pub fn payload(&self, body: &Value) -> Result<Value, Value> {
        let kind = text(body, "type", "buffer");
        let size = requested_size(body)?;
        let pattern = text(body, "pattern", "A");
        let filename = match body.get("filename").and_then(Value::as_str) {
            Some(name) if !name.is_empty() => name.to_string(),
            _ => format!("payload_{}", epoch()),
        };
        if size > MAX_FILE_SIZE {
            return Err(json!({"error": "Payload size too large (max 100MB)"}));
        }
        let content = match kind.as_str() {
            "buffer" => {
                if pattern.is_empty() {
                    return Err(json!({"error": "Pattern must not be empty"}));
                }
                pattern.repeat(size / pattern.chars().count())
            }
            "cyclic" => (0..size)
                .map(|i| ALPHABET[i % ALPHABET.len()] as char)
                .collect(),
            "random" => {
                let mut state = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|since| since.as_nanos() as u64)
                    .unwrap_or(0x9E3779B97F4A7C15)
                    | 1;
                (0..size)
                    .map(|_| {
                        state = state
                            .wrapping_mul(6364136223846793005)
                            .wrapping_add(1442695040888963407);
                        ALPHANUMERIC[(state >> 33) as usize % ALPHANUMERIC.len()] as char
                    })
                    .collect()
            }
            _ => return Err(json!({"error": "Invalid payload type"})),
        };
        let mut result = self.create(&filename, &content, false);
        result["payload_info"] = json!({"type": kind, "size": size, "pattern": pattern});
        Ok(result)
    }

    fn parent<'a>(&self, path: &'a Path, create: bool) -> Result<(OwnedFd, &'a OsStr), Errno> {
        let parent = self.directory(path.parent().unwrap_or(Path::new("")), create)?;
        Ok((parent, path.file_name().unwrap_or(OsStr::new("."))))
    }

    fn directory(&self, path: &Path, create: bool) -> Result<OwnedFd, Errno> {
        let root = self.root.as_ref().map_err(|err| *err)?;
        let mut dir = open_dir(root.as_fd(), OsStr::new("."))?;
        for name in path {
            dir = match open_dir(dir.as_fd(), name) {
                Err(Errno::NOENT) if create => {
                    match mkdirat(&dir, name, Mode::from_raw_mode(0o777)) {
                        Ok(()) | Err(Errno::EXIST) => {}
                        Err(err) => return Err(err),
                    }
                    open_dir(dir.as_fd(), name)?
                }
                result => result?,
            };
        }
        Ok(dir)
    }
}

fn relative_path(name: &str) -> Result<PathBuf, Value> {
    let mut path = PathBuf::new();
    for component in Path::new(name).components() {
        match component {
            Component::Normal(part) => path.push(part),
            Component::CurDir => {}
            Component::ParentDir if path.pop() => {}
            _ => return Err(denied()),
        }
    }
    Ok(path)
}

fn dir_flags() -> OFlags {
    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC
}

fn open_dir(parent: BorrowedFd<'_>, name: &OsStr) -> Result<OwnedFd, Errno> {
    openat(parent, name, dir_flags(), Mode::empty()).map_err(|err| {
        if err == Errno::NOTDIR
            && statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)
                .is_ok_and(|stat| file_type(&stat) == FileType::Symlink)
        {
            Errno::LOOP
        } else {
            err
        }
    })
}

fn entry_name(name: &CStr) -> Option<&OsStr> {
    match name.to_bytes() {
        b"." | b".." => None,
        bytes => Some(OsStr::from_bytes(bytes)),
    }
}

fn file_type(stat: &Stat) -> FileType {
    FileType::from_raw_mode(stat.st_mode)
}

fn modified(stat: &Stat) -> Option<SystemTime> {
    jiff::Timestamp::new(stat.st_mtime, stat.st_mtime_nsec.try_into().ok()?)
        .ok()?
        .try_into()
        .ok()
}

fn remove(parent: BorrowedFd<'_>, name: &OsStr) -> Result<(), Errno> {
    match file_type(&statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)?) {
        FileType::Symlink => return Err(Errno::LOOP),
        FileType::Directory => {}
        _ => return unlinkat(parent, name, AtFlags::empty()),
    }
    let mut stack = vec![(name.to_owned(), Dir::new(open_dir(parent, name)?)?)];
    while let Some((_, dir)) = stack.last_mut() {
        if let Some(entry) = dir.next().transpose()? {
            let Some(name) = entry_name(entry.file_name()) else {
                continue;
            };
            let fd = dir.fd()?;
            if file_type(&statat(fd, name, AtFlags::SYMLINK_NOFOLLOW)?) == FileType::Directory {
                let child = Dir::new(open_dir(fd, name)?)?;
                stack.push((name.to_owned(), child));
            } else {
                unlinkat(fd, name, AtFlags::empty())?;
            }
        } else {
            let (name, _) = stack.pop().unwrap();
            let fd = match stack.last() {
                Some((_, dir)) => dir.fd()?,
                None => parent,
            };
            unlinkat(fd, name, AtFlags::REMOVEDIR)?;
        }
    }
    Ok(())
}

fn file_error(err: Errno, create: bool) -> Value {
    match err {
        Errno::LOOP => denied(),
        Errno::NOENT | Errno::NOTDIR | Errno::ISDIR if !create => failure("File does not exist"),
        _ => failure(err),
    }
}

fn requested_size(body: &Value) -> Result<usize, Value> {
    let Some(value) = body.get("size") else {
        return Ok(1024);
    };
    let Some(size) = value
        .as_u64()
        .or_else(|| value.as_i64().and_then(|n| u64::try_from(n).ok()))
    else {
        return Err(json!({"error": "Payload size must be an integer"}));
    };
    let size = usize::try_from(size).unwrap_or(usize::MAX);
    if size > MAX_FILE_SIZE {
        return Err(json!({"error": "Payload size too large (max 100MB)"}));
    }
    Ok(size)
}

fn text(body: &Value, key: &str, default: &str) -> String {
    match body.get(key) {
        Some(Value::String(value)) => value.clone(),
        Some(_) => String::new(),
        None => default.to_string(),
    }
}

fn epoch() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_secs())
        .unwrap_or(0)
}

fn denied() -> Value {
    failure("Path escapes the files directory")
}

fn failure(error: impl std::fmt::Display) -> Value {
    json!({"success": false, "error": error.to_string()})
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, os::unix::fs::symlink};

    thread_local! {
        pub(super) static AFTER_OPEN_PARENT: Cell<Option<Box<dyn FnOnce()>>> = const { Cell::new(None) };
    }

    #[test]
    fn swapping_parent_before_leaf_open_cannot_redirect_create() {
        let scratch =
            std::env::temp_dir().join(format!("hexstrike-parent-swap-{}", std::process::id()));
        fs::create_dir(&scratch).unwrap();
        let base = scratch.join("files");
        let outside = scratch.join("outside");
        let files = Files::new(base.clone());
        fs::create_dir(base.join("parent")).unwrap();
        fs::create_dir(&outside).unwrap();
        AFTER_OPEN_PARENT.set(Some(Box::new({
            let base = base.clone();
            let outside = outside.clone();
            move || {
                fs::rename(base.join("parent"), base.join("original")).unwrap();
                symlink(outside, base.join("parent")).unwrap();
            }
        })));
        assert_eq!(files.create("parent/note", "hello", false)["success"], true);
        assert_eq!(
            fs::read_to_string(base.join("original/note")).unwrap(),
            "hello"
        );
        assert!(fs::read_dir(outside).unwrap().next().is_none());
        fs::remove_dir_all(scratch).unwrap();
    }
}
