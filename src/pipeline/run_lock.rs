//! One run at a time in a directory (issue #290).
//!
//! A run deletes what the databases hold of the files it indexes, writes them
//! again and ends by saving a state file that tells they are indexed. Another
//! one going on at the same time could save its own after such a deletion, by
//! a run that was then stopped: the index lacked those files for good. The
//! runs of a directory wait for one another instead, on a lock the system
//! releases however the process holding it ends.

use std::fs::{File, OpenOptions, TryLockError};
use std::path::Path;
use std::time::Duration;

use tracing::warn;

use crate::pipeline::state::STATE_DIR;

/// The file the runs of a directory lock, in its [`STATE_DIR`]. It is never
/// deleted: a run could lock the deleted one while another locks a new one.
const LOCK_FILE: &str = "index.lock";

/// How often a run looks whether the one it waits for has ended.
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// Keeps the other runs of a directory waiting until it is dropped.
pub(crate) struct RunLock {
    /// `None` where files cannot be locked.
    _file: Option<File>,
}

impl RunLock {
    /// Waits until no other run is going on in `repo_path`.
    ///
    /// A directory whose files cannot be locked, on a file system that has no
    /// locks for one, is indexed all the same: its runs are not kept apart.
    pub(crate) async fn acquire(repo_path: &str) -> Self {
        let locked = match open_lock_file(repo_path) {
            Ok(file) => lock(file, repo_path).await,
            Err(e) => Err(e),
        };
        let file = locked.inspect_err(|e| {
            warn!("Cannot lock {repo_path}: {e}. Two runs of it at a time may lose entities");
        });
        Self { _file: file.ok() }
    }
}

fn open_lock_file(repo_path: &str) -> std::io::Result<File> {
    let state_dir = Path::new(repo_path).join(STATE_DIR);
    std::fs::create_dir_all(&state_dir)?;
    // Written to, as NFS asks for of a file it locks, but never changed.
    let mut options = OpenOptions::new();
    options.create(true).truncate(false).write(true);
    options.open(state_dir.join(LOCK_FILE))
}

/// `file` once it is locked.
async fn lock(file: File, repo_path: &str) -> std::io::Result<File> {
    let mut is_waiting = false;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::Error(e)) => return Err(e),
            Err(TryLockError::WouldBlock) => {
                if !is_waiting {
                    warn!("Another run is indexing {repo_path}: waiting for it to end");
                    is_waiting = true;
                }
                tokio::time::sleep(POLL_INTERVAL).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether `repo_path` can be locked without waiting much.
    async fn is_free(repo_path: &str) -> bool {
        let lock = RunLock::acquire(repo_path);
        tokio::time::timeout(3 * POLL_INTERVAL, lock).await.is_ok()
    }

    #[tokio::test]
    async fn the_runs_of_a_directory_wait_for_one_another() {
        let [one, other] = [(); 2].map(|()| tempfile::tempdir().expect("a directory"));
        let path = one.path().to_str().expect("a UTF-8 path").to_string();
        let first = RunLock::acquire(&path).await;
        assert!(first._file.is_some());
        assert!(!is_free(&path).await);
        assert!(is_free(other.path().to_str().expect("a UTF-8 path")).await);

        let second = tokio::spawn(async move { RunLock::acquire(&path).await });
        tokio::time::sleep(2 * POLL_INTERVAL).await;
        assert!(!second.is_finished());
        drop(first);
        let second = second.await.expect("the lock");
        assert!(second._file.is_some());
        let path = one.path().to_str().expect("a UTF-8 path");
        assert!(!is_free(path).await);
        drop(second);
        assert!(is_free(path).await);
    }

    /// Without a lock file there is nothing to wait for: `.knot` is a file.
    #[tokio::test]
    async fn a_directory_without_locks_is_indexed() {
        let dir = tempfile::tempdir().expect("a directory");
        std::fs::write(dir.path().join(STATE_DIR), "").expect("write a file");
        let path = dir.path().to_str().expect("a UTF-8 path");
        let first = RunLock::acquire(path).await;
        assert!(first._file.is_none());
        assert!(is_free(path).await);
    }
}
