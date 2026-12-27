//! Small filesystem primitives shared by build outputs, caches, and bundle
//! writers. Writers go through a same-directory temporary file followed by
//! rename so readers never observe a truncated artifact.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Rename `tmp` over `path`. Unix-like platforms replace atomically. Windows
/// does not replace an existing destination through `rename`; fall back to
/// remove+rename there so repeated builds remain usable, while still keeping
/// the fully written temp file as the only source of the new bytes.
fn rename_replacing(tmp: &Path, path: &Path) -> std::io::Result<()> {
    match std::fs::rename(tmp, path) {
        Ok(()) => Ok(()),
        Err(first_error) => {
            if path.symlink_metadata().is_ok() {
                std::fs::remove_file(path)?;
                match std::fs::rename(tmp, path) {
                    Ok(()) => return Ok(()),
                    Err(second_error) => return Err(second_error),
                }
            }
            Err(first_error)
        }
    }
}

fn temp_sibling(path: &Path, label: &str) -> PathBuf {
    let unique = format!(
        ".{}.{}.{}.{}.{}",
        label,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0),
        TEMP_COUNTER.fetch_add(1, Ordering::Relaxed),
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("artifact")
    );
    path.with_file_name(unique)
}

/// Atomically write `bytes` to `path` when the platform supports same-directory
/// rename replacement. The temporary file is removed if the final rename fails.
pub fn write_file_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = temp_sibling(path, "write");
    std::fs::write(&tmp, bytes)?;
    if let Err(error) = rename_replacing(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(error);
    }
    Ok(())
}

/// Atomically copy a file, preserving permission bits through `fs::copy` and
/// exposing either the complete destination or the previous contents.
pub fn copy_file_atomic(source: &Path, destination: &Path) -> std::io::Result<()> {
    if let Some(parent) = destination.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = temp_sibling(destination, "copy");
    std::fs::copy(source, &tmp)?;
    if let Err(error) = rename_replacing(&tmp, destination) {
        let _ = std::fs::remove_file(&tmp);
        return Err(error);
    }
    Ok(())
}
