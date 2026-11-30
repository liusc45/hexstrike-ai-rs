use std::{
    fs,
    path::{Component, Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use serde_json::{Value, json};

const MAX_FILE_SIZE: usize = 100 * 1024 * 1024;
const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ";
const ALPHANUMERIC: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";

#[derive(Clone)]
pub struct Files {
    base: PathBuf,
    real_base: PathBuf,
}

impl Files {
    pub fn new(base: PathBuf) -> Self {
        let _ = fs::create_dir_all(&base);
        let real_base = fs::canonicalize(&base).unwrap_or_else(|_| base.clone());
        Self { base, real_base }
    }

    pub fn create(&self, name: &str, content: &str, _binary: bool) -> Value {
        let Ok(path) = self.resolve(name) else {
            return denied();
        };
        if content.len() > MAX_FILE_SIZE {
            return failure(format!("File size exceeds {MAX_FILE_SIZE} bytes"));
        }
        let written = path
            .parent()
            .map(fs::create_dir_all)
            .transpose()
            .and_then(|_| fs::write(&path, content));
        match written {
            Ok(()) => json!({
                "success": true,
                "path": path.to_string_lossy(),
                "size": content.chars().count(),
            }),
            Err(error) => failure(error.to_string()),
        }
    }

    pub fn modify(&self, name: &str, content: &str, append: bool) -> Value {
        let Ok(path) = self.resolve(name) else {
            return denied();
        };
        if !path.is_file() {
            return failure("File does not exist");
        }
        let written = if append {
            use std::io::Write;
            fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .and_then(|mut file| file.write_all(content.as_bytes()))
        } else {
            fs::write(&path, content)
        };
        match written {
            Ok(()) => json!({"success": true, "path": path.to_string_lossy()}),
            Err(error) => failure(error.to_string()),
        }
    }

    pub fn delete(&self, name: &str) -> Value {
        let Ok(path) = self.resolve(name) else {
            return denied();
        };
        if path == self.base || fs::canonicalize(&path).is_ok_and(|real| real == self.real_base) {
            return denied();
        }
        let removed = if path.is_dir() {
            fs::remove_dir_all(&path)
        } else if path.exists() {
            fs::remove_file(&path)
        } else {
            return failure("File does not exist");
        };
        match removed {
            Ok(()) => json!({"success": true}),
            Err(error) => failure(error.to_string()),
        }
    }

    pub fn list(&self, directory: &str) -> Value {
        let Ok(path) = self.resolve(directory) else {
            return denied();
        };
        let Ok(entries) = fs::read_dir(&path) else {
            return failure("Directory does not exist");
        };
        let files: Vec<Value> = entries
            .flatten()
            .map(|entry| {
                let metadata = entry.metadata().ok();
                let is_dir = metadata.as_ref().is_some_and(|meta| meta.is_dir());
                json!({
                    "name": entry.file_name().to_string_lossy(),
                    "type": if is_dir { "directory" } else { "file" },
                    "size": metadata.as_ref().filter(|_| !is_dir).map_or(0, |meta| meta.len()),
                    "modified": metadata.as_ref().and_then(|meta| meta.modified().ok()).map_or_else(String::new, iso),
                })
            })
            .collect();
        json!({"success": true, "files": files})
    }

    pub fn payload(&self, body: &Value) -> Result<Value, Value> {
        let kind = text(body, "type", "buffer");
        let size = match requested_size(body) {
            Ok(size) => size,
            Err(error) => return Err(error),
        };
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

    fn resolve(&self, name: &str) -> Result<PathBuf, ()> {
        let mut path = self.base.clone();
        let mut depth = 0usize;
        for component in Path::new(name).components() {
            match component {
                Component::Normal(part) => {
                    depth += 1;
                    path.push(part);
                }
                Component::CurDir => {}
                Component::ParentDir => {
                    depth = depth.checked_sub(1).ok_or(())?;
                    path.pop();
                }
                _ => return Err(()),
            }
        }
        let mut prefix = self.base.clone();
        for component in path
            .strip_prefix(&self.base)
            .unwrap_or(Path::new(""))
            .components()
        {
            prefix.push(component);
            if fs::symlink_metadata(&prefix).is_ok_and(|meta| meta.is_symlink()) {
                return Err(());
            }
        }
        let mut ancestor = path.as_path();
        let real = loop {
            match fs::canonicalize(ancestor) {
                Ok(real) => break real.join(path.strip_prefix(ancestor).unwrap_or(Path::new(""))),
                Err(_) => match ancestor.parent() {
                    Some(parent) => ancestor = parent,
                    None => break path.clone(),
                },
            }
        };
        if real.starts_with(&self.real_base) {
            Ok(path)
        } else {
            Err(())
        }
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

fn iso(time: SystemTime) -> String {
    crate::envelope::iso(time)
}

fn denied() -> Value {
    failure("Path escapes the files directory")
}

fn failure(error: impl std::fmt::Display) -> Value {
    json!({"success": false, "error": error.to_string()})
}
