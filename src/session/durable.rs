//! The file operations every durable write goes through.
//!
//! Flushing a file makes its contents durable, not its name: a new entry, or
//! a rename, survives a power cut for certain only after the directory that
//! holds it is flushed too. `sync_parent` is that step, and each function
//! here that publishes a name ends with it. Functions that only stage say so.
//!
//! Test builds also record each operation, after it succeeds, so that
//! `crash_tests` can rebuild the disk states a power cut could leave.

use crate::{Result, game::named};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

/// Create a file that must not exist and flush its contents. The name is not
/// durable until its directory is flushed: finish with `sync_directory`.
pub fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    #[cfg(all(test, unix))]
    record::refused(path)?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| named(path, error))?;
    #[cfg(all(test, unix))]
    record::push(record::Op::Create(path.into()));
    file.write_all(bytes).map_err(|error| named(path, error))?;
    #[cfg(all(test, unix))]
    record::push(record::Op::Data(path.into(), bytes.into()));
    file.sync_all().map_err(|error| named(path, error))?;
    #[cfg(all(test, unix))]
    record::push(record::Op::SyncFile(path.into()));
    Ok(())
}

/// Create a directory that must not exist. Its name is not durable until its
/// parent is flushed: finish with `sync_parent` or `rename`.
pub(super) fn create_dir(path: &Path) -> std::io::Result<()> {
    fs::create_dir(path).map_err(|error| named(path, error))?;
    #[cfg(all(test, unix))]
    record::push(record::Op::CreateDir(path.into()));
    Ok(())
}

/// Create a directory and any missing parents, each one durable on return.
/// A directory that is already there costs no flush.
pub fn create_dir_all(path: &Path) -> Result<()> {
    if path.is_dir() {
        return Ok(());
    }
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        create_dir_all(parent)?;
    }
    match create_dir(path) {
        // Another process made it first, and may not have flushed it yet.
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && path.is_dir() => {}
        made => made?,
    }
    sync_parent(path)
}

/// Write a whole file beside `target`, then rename it into place: after a
/// power cut `target` is absent or the earlier file, or it is this one.
pub(super) fn replace(target: &Path, bytes: &[u8]) -> Result<()> {
    let name = target
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("A published file needs a name")?;
    // Created new, so a link planted at the name is never followed.
    let staged = target.with_file_name(format!(".pending-{name}-{}", super::store::unique_name()?));
    write_new(&staged, bytes)?;
    rename(&staged, target)
}

/// Remove a file, durably. One that is not there is removed already.
pub(super) fn remove_file(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    }
    #[cfg(all(test, unix))]
    record::push(record::Op::Remove(path.into()));
    sync_parent(path)
}

/// Remove a session directory. Its manifest goes first, durably, so that no
/// power cut leaves part of a session that still looks like one.
pub(super) fn remove_session(path: &Path) -> Result<()> {
    remove_file(&path.join("session.json"))?;
    fs::remove_dir_all(path)?;
    #[cfg(all(test, unix))]
    record::push(record::Op::Remove(path.into()));
    sync_parent(path)
}

/// Rename within one directory and make the new name durable.
pub fn rename(from: &Path, to: &Path) -> Result<()> {
    fs::rename(from, to).map_err(|error| named(to, error))?;
    #[cfg(all(test, unix))]
    record::push(record::Op::Rename(from.into(), to.into()));
    sync_parent(to)
}

/// Make the entry at `path` durable by flushing the directory that holds it.
pub fn sync_parent(path: &Path) -> Result<()> {
    sync_directory(&parent(path))
}

fn parent(path: &Path) -> PathBuf {
    match path.parent() {
        Some(parent) if parent.as_os_str().is_empty() => PathBuf::from("."),
        Some(parent) => parent.into(),
        None => path.into(),
    }
}

/// Make every entry in a directory durable.
pub fn sync_directory(path: &Path) -> Result<()> {
    #[cfg(unix)]
    fs::File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| named(path, error))?;
    // Rust has no portable Windows directory-flush primitive. File contents are
    // flushed above; sudden power-loss durability still needs platform evidence.
    #[cfg(not(unix))]
    let _ = path;
    #[cfg(all(test, unix))]
    record::push(record::Op::SyncDir(path.into()));
    Ok(())
}

/// The operations this thread performed, in order. Test builds only.
#[cfg(all(test, unix))]
pub(super) mod record {
    use std::{cell::RefCell, path::PathBuf, rc::Rc};

    #[derive(Clone, Debug)]
    pub enum Op {
        CreateDir(PathBuf),
        Create(PathBuf),
        Data(PathBuf, Rc<[u8]>),
        SyncFile(PathBuf),
        SyncDir(PathBuf),
        Rename(PathBuf, PathBuf),
        /// A file, or a directory with everything in it.
        Remove(PathBuf),
    }

    thread_local! {
        static LOG: RefCell<Option<Vec<Op>>> = const { RefCell::new(None) };
    }

    thread_local! {
        static REFUSED: RefCell<Option<&'static str>> = const { RefCell::new(None) };
    }

    /// Let writing a new file of this name fail on this thread, as a full
    /// disk would. None ends it.
    pub fn refuse(name: Option<&'static str>) {
        REFUSED.set(name);
    }

    pub fn refused(path: &std::path::Path) -> std::io::Result<()> {
        match REFUSED.with_borrow(|name| name.is_some_and(|name| path.ends_with(name))) {
            true => Err(std::io::ErrorKind::StorageFull.into()),
            false => Ok(()),
        }
    }

    pub fn push(op: Op) {
        LOG.with_borrow_mut(|log| {
            if let Some(log) = log {
                log.push(op);
            }
        });
    }

    pub fn start() {
        LOG.set(Some(Vec::new()));
    }

    /// How many operations are recorded so far.
    pub fn len() -> usize {
        LOG.with_borrow(|log| log.as_ref().map_or(0, Vec::len))
    }

    pub fn stop() -> Vec<Op> {
        LOG.take().unwrap_or_default()
    }
}
