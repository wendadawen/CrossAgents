use std::path::{Component, Path, PathBuf, Prefix};

use crossagents_orchestrator::files::{FileError, rel_of, resolve_in_root};
use crossagents_orchestrator::{FilesScope, Orchestrator};

/// Who named a path the hub is about to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathSource {
    /// An agent, a tool call or anything else not the person: the path must stay inside the
    /// working directory it is judged against.
    Agent,
    /// A file the person picked in the GUI themselves: the one exception, allowed anywhere,
    /// and said so in [`Confined::source`]. Today a pick reaches the hub only as uploaded
    /// bytes (`attachments::store`, which takes no path at all); an entry that takes a picked
    /// path must pass this explicitly, so the exemption shows at the call site.
    PickedByPerson,
}

/// A path that passed [`confine`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Confined {
    /// The canonical path: `..`, symlinks and junctions resolved, without `\\?\`.
    pub abs: PathBuf,
    /// Its place inside the root with `/`; `None` only for a person's pick outside it.
    pub rel: Option<String>,
    pub source: PathSource,
}

/// Where `input` points, if it may be read for `source`: inside `root` (the agent's working
/// directory) for [`PathSource::Agent`]. Refused as [`FileError::Outside`]:
///
/// - a relative path whose `..` climbs above the root, judged before the file system is asked;
/// - an absolute path on another drive, a UNC share (`\\server\share`, `//server/share`,
///   `\\?\UNC\…`), a device path (`\\.\`, `\\?\GLOBALROOT`), a drive-relative `C:x` or a
///   root-relative `\x`, also before the file system is asked (no share is ever contacted);
/// - anything whose canonical path is not under the canonical root: `..` through a
///   symlink or junction, a link that leads out, an absolute path elsewhere on the drive.
///
/// `\` and `/` are the same separator. A missing file is [`FileError::NotFound`].
pub fn confine(root: &Path, input: &str, source: PathSource) -> Result<Confined, FileError> {
    if input.contains('\0') {
        return Err(FileError::BadRequest(
            "the path contains a NUL byte".to_owned(),
        ));
    }
    let root = dunce::canonicalize(root)
        .map_err(|_| FileError::NotFound(format!("no workspace at {}", root.display())))?;
    let path = PathBuf::from(native_separators(input));
    if source == PathSource::Agent {
        precheck(&root, input)?;
    }
    let joined = if is_anchored(&path) {
        path
    } else {
        root.join(path)
    };
    let abs = dunce::canonicalize(&joined)
        .map_err(|_| FileError::NotFound(format!("{input} in {}", root.display())))?;
    let rel = rel_of(&root, &abs);
    if rel.is_none() && source == PathSource::Agent {
        return Err(FileError::Outside(input.to_owned()));
    }
    Ok(Confined { abs, rel, source })
}

/// A path an agent named, checked against several roots in order: the first root the path
/// is inside wins, and its [`Confined::rel`] is relative to that root. For each root, a
/// share or device path is refused before the file system is asked ([`refuse_remote`], so
/// no share is ever contacted), then [`resolve_in_root`] resolves it canonically and refuses
/// `..` above the root, a symlink or junction that leads out and an absolute path elsewhere
/// (and `.git`), exactly as before. Each root is judged on its own, so a path is never let
/// through by mixing them. Refused, the error is the first root's, unchanged.
///
/// The image endpoint uses it for "the working directory or the system temp directory"
/// (agents are told to leave images for the person in the temp directory).
pub fn confine_any(roots: &[&Path], input: &str) -> Result<Confined, FileError> {
    let mut first = None;
    for root in roots {
        let judged = refuse_remote(root, input).and_then(|()| resolve_in_root(root, input));
        match judged {
            Ok((abs, rel)) => {
                return Ok(Confined {
                    abs,
                    rel: Some(rel),
                    source: PathSource::Agent,
                });
            }
            Err(err) => {
                first.get_or_insert(err);
            }
        }
    }
    Err(first.unwrap_or_else(|| FileError::Outside(input.to_owned())))
}

/// The system temp directories an agent may leave a file in, canonical and without repeats:
/// `std::env::temp_dir()`, and on unix also `/tmp` (on macOS `temp_dir()` is under
/// `/var/folders/…`, while agents write to `/tmp`, really `/private/tmp`). A directory that
/// does not exist is left out. Every entry that accepts a file "in the system temp directory"
/// takes its roots from here, so the set is the same everywhere.
pub fn temp_roots() -> Vec<PathBuf> {
    let mut candidates = vec![std::env::temp_dir()];
    #[cfg(unix)]
    candidates.push(PathBuf::from("/tmp"));
    let mut roots: Vec<PathBuf> = Vec::new();
    for candidate in candidates {
        let Ok(canonical) = dunce::canonicalize(&candidate) else {
            continue;
        };
        if !roots.contains(&canonical) {
            roots.push(canonical);
        }
    }
    roots
}

/// The part of [`confine`] made before the file system is asked, for an entry that resolves
/// the path itself afterwards (canonically, as `resolve_in_root` does): refuses a NUL byte,
/// a `..` above `root`, and an absolute path on another drive or share than `root`'s, so a
/// UNC path an agent names never makes the hub contact that share.
pub fn precheck(root: &Path, input: &str) -> Result<(), FileError> {
    if input.contains('\0') {
        return Err(FileError::BadRequest(
            "the path contains a NUL byte".to_owned(),
        ));
    }
    let path = PathBuf::from(native_separators(input));
    lexically_within(root, &path).ok_or_else(|| FileError::Outside(input.to_owned()))
}

/// Whether `input` names a network share or a device (`\\server\share`, `//server/share`,
/// `\\?\UNC\…`, `\\.\…`, `\\?\GLOBALROOT…`) rather than a local drive. Always `false` off
/// Windows, where `//x` is just the root.
pub fn names_remote(input: &str) -> bool {
    let path = PathBuf::from(native_separators(input));
    matches!(
        path.components().next(),
        Some(Component::Prefix(prefix)) if !matches!(
            prefix.kind(),
            Prefix::Disk(_) | Prefix::VerbatimDisk(_)
        )
    )
}

/// What an entry that resolves a path canonically afterwards (`resolve_in_root`, which
/// already refuses `..`, links and absolute paths that land outside) adds before it: a path
/// on a share or device is refused unless it is on `root`'s own share and inside it, so the
/// hub never contacts a share an agent names (and never leaks its credentials to it).
pub fn refuse_remote(root: &Path, input: &str) -> Result<(), FileError> {
    if names_remote(input) {
        precheck(root, input)
    } else {
        Ok(())
    }
}

/// [`refuse_remote`] for an entry of the file API, which knows its scope rather than its
/// root: the root is looked up only when `input` names a share or device.
pub async fn refuse_remote_in(
    orchestrator: &Orchestrator,
    scope: FilesScope<'_>,
    input: &str,
) -> Result<(), FileError> {
    if !names_remote(input) {
        return Ok(());
    }
    let root = orchestrator.files_root(scope).await?;
    refuse_remote(&root, input)
}

/// `inputs` for `files/resolve`, with each one [`refuse_remote`] refuses replaced by a path
/// that resolves to nothing (a NUL byte), so it answers `None` like any outside path while
/// the share is never contacted; the response still names the inputs as they were sent.
pub async fn without_remote(
    orchestrator: &Orchestrator,
    scope: FilesScope<'_>,
    inputs: &[String],
) -> Result<Vec<String>, FileError> {
    if !inputs.iter().any(|input| names_remote(input)) {
        return Ok(inputs.to_vec());
    }
    let root = orchestrator.files_root(scope).await?;
    Ok(inputs
        .iter()
        .map(|input| match refuse_remote(&root, input) {
            Ok(()) => input.clone(),
            Err(_) => "\0".to_owned(),
        })
        .collect())
}

/// `input` with the separator of this system, so a Windows prefix (`\\server\share`) is
/// read as one whichever way it was written.
fn native_separators(input: &str) -> String {
    if cfg!(windows) {
        input.replace('/', "\\")
    } else {
        input.replace('\\', "/")
    }
}

/// Whether `path` starts at a drive, share or root rather than at the working directory.
fn is_anchored(path: &Path) -> bool {
    matches!(
        path.components().next(),
        Some(Component::Prefix(_) | Component::RootDir)
    )
}

/// One component as compared: a drive as `C:` (verbatim or not), a share as
/// `//server/share`, a root as `""`; `None` for prefixes no workspace is under (`\\.\`,
/// `\\?\GLOBALROOT`).
fn part(component: Component<'_>) -> Option<String> {
    Some(match component {
        Component::Prefix(prefix) => match prefix.kind() {
            Prefix::Disk(d) | Prefix::VerbatimDisk(d) => {
                format!("{}:", (d as char).to_ascii_uppercase())
            }
            Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
                format!("//{}/{}", server.to_string_lossy(), share.to_string_lossy())
            }
            Prefix::Verbatim(_) | Prefix::DeviceNS(_) => return None,
        },
        Component::RootDir => String::new(),
        Component::CurDir => ".".to_owned(),
        Component::ParentDir => "..".to_owned(),
        Component::Normal(name) => name.to_string_lossy().into_owned(),
    })
}

fn same_part(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

/// The check made before the file system is asked: `Some(())` when `path` may be inside
/// `root` (canonical). A relative path must not climb above the root; an absolute one must
/// be on the root's own drive or share. Anything else on that drive is left to the canonical
/// check, which also knows short names (`LINKKZ~1`) and links.
fn lexically_within(root: &Path, path: &Path) -> Option<()> {
    let anchor_of = |path: &Path| -> Option<Vec<String>> {
        path.components()
            .take_while(|c| matches!(c, Component::Prefix(_) | Component::RootDir))
            .map(part)
            .collect()
    };
    let anchor = anchor_of(path)?;
    if anchor.is_empty() {
        // Relative: from the root, and never above it.
        let mut depth = 0usize;
        for component in path.components() {
            match component {
                Component::CurDir => {}
                Component::ParentDir => depth = depth.checked_sub(1)?,
                _ => depth += 1,
            }
        }
        return Some(());
    }
    // Anchored: the same drive or share and root as the working directory. A drive-relative
    // `C:x` or a root-relative `\x` has only half of the anchor, and is refused.
    let root_anchor = anchor_of(root)?;
    if anchor.len() != root_anchor.len()
        || !anchor
            .iter()
            .zip(&root_anchor)
            .all(|(a, b)| same_part(a, b))
    {
        return None;
    }
    Some(())
}
