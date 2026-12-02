use std::ffi::OsString;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// The normalized identity of a resource path.
///
/// Absolute, symlinks resolved, `.` and `..` gone. A path that does not exist yet is
/// resolved as far as it does exist and the rest is appended, so deleting a build directory
/// does not rename its lock. On Windows the result is lowercase with `\` separators, because
/// `C:\Build` and `c:\build` are the same directory.
pub fn identity(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        match std::env::current_dir() {
            Ok(dir) => dir.join(path),
            Err(_) => path.to_path_buf(),
        }
    };
    normalize(lexical(&resolve_existing_prefix(&absolute)))
}

/// The 32 hex digits that name the lock file for `path`
/// (`sha256(identity(path))`, first 16 bytes).
pub fn lock_name(path: &Path) -> String {
    let digest = Sha256::digest(identity(path).to_string_lossy().as_bytes());
    digest[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The lock file for `path`.
pub fn lock_path(locks_dir: &Path, path: &Path) -> PathBuf {
    locks_dir.join(format!("{}.lock", lock_name(path)))
}

/// The directory holding the records of everybody holding `path`'s lock.
pub fn holders_dir(locks_dir: &Path, path: &Path) -> PathBuf {
    locks_dir.join(format!("{}.holders", lock_name(path)))
}

/// Drops `.` and `..` components without touching the file system. Only used on the part of a
/// path that does not exist — whatever does exist went through `canonicalize`, which already
/// resolved it.
fn lexical(path: &Path) -> PathBuf {
    use std::path::Component;

    let mut cleaned = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !cleaned.pop() && !path.is_absolute() {
                    cleaned.push(component.as_os_str());
                }
            }
            other => cleaned.push(other.as_os_str()),
        }
    }
    cleaned
}

/// Resolves symlinks in the longest prefix of `absolute` that exists.
fn resolve_existing_prefix(absolute: &Path) -> PathBuf {
    let mut anchor = absolute;
    let mut tail: Vec<OsString> = Vec::new();
    loop {
        if let Ok(resolved) = std::fs::canonicalize(anchor) {
            let mut path = resolved;
            for part in tail.iter().rev() {
                path.push(part);
            }
            return path;
        }
        // The last component, not `file_name()`: a path that ends in `..` has no file name,
        // and it must still be kept in the tail so that the symlinks above it resolve.
        match (anchor.parent(), anchor.components().next_back()) {
            (Some(parent), Some(last)) => {
                tail.push(last.as_os_str().to_os_string());
                anchor = parent;
            }
            _ => return absolute.to_path_buf(),
        }
    }
}

/// Windows: one case, one separator. Elsewhere the path is already the identity.
#[cfg(windows)]
fn normalize(path: PathBuf) -> PathBuf {
    let mut text: String = path.to_string_lossy().replace('/', "\\").to_lowercase();
    while text.len() > 3 && text.ends_with('\\') {
        text.pop();
    }
    PathBuf::from(text)
}

#[cfg(not(windows))]
fn normalize(path: PathBuf) -> PathBuf {
    path
}
