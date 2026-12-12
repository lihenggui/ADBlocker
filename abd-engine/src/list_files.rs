// Copyright (C) 2026 Mercury Li
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License version 3 as
// published by the Free Software Foundation.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program. If not, see <https://www.gnu.org/licenses/>.

//! Inventory and bounded reads for the list files on disk.

use std::hash::{Hash as _, Hasher as _};
use std::io;
use std::path::{Path, PathBuf};

use crate::files;
use crate::list_url::{MOVED, copy_names};

/// Imports, user rules and HTTPS exclusions keep their original bounds.
pub const MAX_LIST: usize = 16 << 20;
pub(crate) const MAX_REMOTE_LIST: usize = 24 << 20;
pub(crate) const MAX_LISTS: usize = 64 << 20;
pub(crate) const MAX_COMPILED: usize = 128 << 20;

#[derive(Debug)]
enum LimitExceeded {
    List(usize),
    Collection,
}

impl std::fmt::Display for LimitExceeded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::List(limit) => write!(
                f,
                "A filter list exceeds the {} MiB per-list limit",
                limit >> 20
            ),
            Self::Collection => write!(
                f,
                "Enabled filter lists and custom rules exceed the {} MiB limit",
                MAX_LISTS >> 20
            ),
        }
    }
}

impl std::error::Error for LimitExceeded {}

pub(crate) fn exceeds_budget(error: &io::Error) -> bool {
    error
        .get_ref()
        .is_some_and(|cause| cause.is::<LimitExceeded>())
}

pub(crate) fn check_budget(dirs: &[&Path], replacing: &[&Path], bytes: u64) -> io::Result<()> {
    let mut total = bytes;
    for file in list_paths(dirs)? {
        if !replacing.contains(&file.as_path()) {
            total = total.saturating_add(file.metadata()?.len());
        }
    }
    if total > MAX_LISTS as u64 {
        return Err(io::Error::other(LimitExceeded::Collection));
    }
    Ok(())
}

pub(crate) fn check_growth(dirs: &[&Path], replacing: &[&Path], bytes: usize) -> io::Result<()> {
    let mut previous = 0u64;
    for file in replacing {
        match file.metadata() {
            Ok(metadata) => previous = previous.saturating_add(metadata.len()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(error),
        }
    }
    // Previously published data may already exceed the budget. Allow writes
    // that reduce it, including when more than one list needs to shrink.
    if bytes as u64 > previous {
        check_budget(dirs, replacing, bytes as u64)?;
    }
    Ok(())
}

/// The `*.txt` files of `dirs` in the order they are loaded, and a number
/// that changes when any of them does: with their names, sizes and times
/// of last change, and with the version of this program, since a new one
/// may read the same lists differently.
pub struct ListFiles {
    pub(crate) paths: Vec<PathBuf>,
    pub generation: u64,
    pub(crate) copies: Option<Vec<u64>>,
}

/// Keep the private state file small even with very many tiny lists.
/// A missing inventory means that a reader cannot confirm any version.
const MAX_REPORTED_COPIES: usize = 512;

pub(crate) fn copy_id(file: &Path, m: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt as _;
    let mut id = std::hash::DefaultHasher::new();
    file.hash(&mut id);
    (
        m.dev(),
        m.ino(),
        m.len(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec(),
    )
        .hash(&mut id);
    id.finish()
}

impl ListFiles {
    pub fn read(dirs: &[&Path]) -> std::io::Result<Self> {
        let mut paths = list_paths(dirs)?;
        paths.sort();
        let mut hasher = std::hash::DefaultHasher::new();
        env!("CARGO_PKG_VERSION").hash(&mut hasher);
        38u32.hash(&mut hasher); // Compiled rule policy, input budget and cache format.
        crate::catalog::cache_identity().hash(&mut hasher);
        let mut copies = (paths.len() <= MAX_REPORTED_COPIES).then(Vec::new);
        for file in &paths {
            let metadata = file.metadata()?;
            let id = copy_id(file, &metadata);
            id.hash(&mut hasher);
            if metadata.is_file()
                && let Some(copies) = &mut copies
            {
                copies.push(id);
            }
        }
        Ok(Self {
            paths,
            copies,
            generation: hasher.finish(),
        })
    }
}

/// The `*.txt` entries of `dir`, the lists, and the error of any entry
/// that cannot be read: a whole inventory stops at it, the readable one
/// leaves it out.
fn lists_in(dir: &Path) -> io::Result<impl Iterator<Item = io::Result<PathBuf>>> {
    let entries = std::fs::read_dir(dir)?.map(|entry| entry.map(|e| e.path()));
    Ok(entries.filter(|path| {
        path.as_ref()
            .map_or(true, |path| path.extension().is_some_and(|e| e == "txt"))
    }))
}

fn list_paths(dirs: &[&Path]) -> io::Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for dir in dirs {
        let entries = match lists_in(dir) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            entries => entries?,
        };
        let start = paths.len();
        for path in entries {
            paths.push(path?);
        }
        prefer_current(dir, &mut paths, start);
    }
    Ok(paths)
}

pub(crate) fn readable_paths(dirs: &[&Path]) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for dir in dirs {
        if let Ok(entries) = lists_in(dir) {
            let start = files.len();
            files.extend(entries.flatten());
            prefer_current(dir, &mut files, start);
        }
    }
    files.sort();
    files
}

fn prefer_current(dir: &Path, files: &mut Vec<PathBuf>, start: usize) {
    if dir.file_name() != Some("lists".as_ref()) {
        return;
    }
    // A reader can see both files between publication and pruning, or
    // after an interrupted update. Only the chosen file enters the cache key.
    for &(old, new) in MOVED {
        let current = copy_names(new)
            .map(|name| dir.join(name))
            .any(|path| files[start..].contains(&path) && path.is_file());
        if current {
            for path in copy_names(old).map(|name| dir.join(name)) {
                if let Some(index) = files[start..].iter().position(|file| *file == path) {
                    files.swap_remove(start + index);
                }
            }
        }
    }
}

pub(crate) fn input_limit(path: &Path) -> usize {
    if path.parent().and_then(Path::file_name) == Some("lists".as_ref())
        && !crate::list_url::local_copy(path)
    {
        MAX_REMOTE_LIST
    } else {
        MAX_LIST
    }
}

/// Reads lists in order. If the collection does not fit, the caller cannot
/// publish any part of this generation.
pub(crate) fn read_lists(
    paths: &[PathBuf],
) -> impl Iterator<Item = std::io::Result<(&Path, String)>> {
    let mut remaining = MAX_LISTS;
    paths.iter().filter_map(move |path| {
        let metadata = match path.metadata() {
            Ok(metadata) => metadata,
            Err(error) => return Some(Err(error)),
        };
        if !metadata.is_file() {
            return None;
        }
        let limit = input_limit(path);
        if metadata.len() > limit as u64 {
            return Some(Err(io::Error::other(LimitExceeded::List(limit))));
        }
        if metadata.len() > remaining as u64 {
            return Some(Err(io::Error::other(LimitExceeded::Collection)));
        }
        let bytes = match files::read_bytes(path, remaining.min(limit)) {
            Ok(bytes) => bytes,
            Err(error) => return Some(Err(error)),
        };
        // Not left out here: a generation that lacks a list is not whole.
        let Ok(text) = String::from_utf8(bytes) else {
            let error = io::Error::new(io::ErrorKind::InvalidData, "a list is not UTF-8 text");
            return Some(Err(error));
        };
        remaining -= text.len();
        Some(Ok((path.as_path(), text)))
    })
}

pub(crate) fn read_list(path: &Path, limit: usize) -> std::io::Result<Option<String>> {
    let metadata = path.metadata()?;
    if !metadata.is_file() || metadata.len() > limit as u64 {
        return Ok(None);
    }
    Ok(String::from_utf8(files::read_bytes(path, limit)?).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_downloaded_filters_get_the_larger_limit() {
        for id in [
            "local://My-Custom-List-2",
            "local://my-list",
            "local://my-list.txt",
            "local://my_list.txt.txt",
        ] {
            let path = Path::new("lists").join(crate::list_url::file_name(id));
            assert_eq!(input_limit(&path), MAX_LIST);
            assert_eq!(input_limit(&path.with_extension("disabled")), MAX_LIST);
        }
        assert_eq!(input_limit(Path::new("rules/user.txt")), MAX_LIST);
        assert_eq!(input_limit(Path::new("exclusions/bundled.txt")), MAX_LIST);
        assert_eq!(input_limit(Path::new("lists/remote.txt")), MAX_REMOTE_LIST);
    }

    #[test]
    fn a_collection_that_exceeds_the_budget_cannot_be_published() {
        let dir = tempfile::tempdir().unwrap();
        for n in 0..MAX_LISTS / MAX_LIST {
            std::fs::File::create(dir.path().join(format!("{n}.txt")))
                .unwrap()
                .set_len(MAX_LIST as u64)
                .unwrap();
        }
        assert!(check_budget(&[dir.path()], &[], 0).is_ok());
        assert!(exceeds_budget(
            &check_budget(&[dir.path()], &[], 1).unwrap_err()
        ));
        std::fs::write(dir.path().join("over-limit.txt"), "||ads.example^\n").unwrap();
        let files = ListFiles::read(&[dir.path()]).unwrap().paths;
        assert!(exceeds_budget(
            &read_lists(&files)
                .collect::<io::Result<Vec<_>>>()
                .unwrap_err()
        ));
        assert!(crate::filter::Filters::load(&[dir.path()], false).is_err());
    }
}
