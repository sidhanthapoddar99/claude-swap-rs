//! Request blocks live in small, immutable shards. Publish their new offsets
//! in the atomic ledger manifest before removing the old shard generations.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use sha2::{Digest, Sha256};

use super::scan::FileState;
use crate::fsx;

pub(super) type Index = BTreeMap<u8, String>;

pub(super) fn shard(path: &Path) -> u8 {
    Sha256::digest(path.as_os_str().as_encoded_bytes())[0] % 64
}

fn filename(slot: u8, id: &str) -> String {
    format!("{slot:02x}-{id}.pack")
}

fn valid_name(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".pack") else {
        return false;
    };
    let Some((slot, id)) = stem.split_once('-') else {
        return false;
    };
    slot.len() == 2
        && id.len() == 64
        && slot
            .bytes()
            .chain(id.bytes())
            .all(|ch| ch.is_ascii_hexdigit())
}

#[derive(Debug)]
pub(super) struct ReadError(anyhow::Error);

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:#}", self.0)
    }
}

impl std::error::Error for ReadError {}

pub(super) struct Store {
    dir: PathBuf,
    verified: RefCell<BTreeSet<u8>>,
}

impl Store {
    pub fn new(dir: &Path) -> Self {
        Self {
            dir: dir.join("request-blocks"),
            verified: RefCell::default(),
        }
    }

    pub fn check(&self, index: &Index, files: &[FileState]) -> Result<()> {
        let mut lengths = BTreeMap::<u8, u64>::new();
        for file in files.iter().filter(|file| file.packed_size != 0) {
            let len = lengths.entry(shard(&file.path)).or_default();
            *len = (*len).max(file.block_offset.saturating_add(file.packed_size as u64));
        }
        for (slot, expected) in lengths {
            let id = index
                .get(&slot)
                .context("missing request shard ID in ledger.json")
                .map_err(ReadError)?;
            let path = self.shard_path(slot, id)?;
            let meta = fs::metadata(&path)
                .with_context(|| format!("cannot stat {}", path.display()))
                .map_err(ReadError)?;
            if !meta.is_file() || meta.len() != expected {
                return Err(
                    ReadError(anyhow::anyhow!("invalid request shard {}", path.display())).into(),
                );
            }
        }
        Ok(())
    }

    fn shard_path(&self, slot: u8, id: &str) -> Result<PathBuf> {
        let name = filename(slot, id);
        if !valid_name(&name) {
            return Err(
                ReadError(anyhow::anyhow!("invalid request shard ID in ledger.json")).into(),
            );
        }
        Ok(self.dir.join(name))
    }

    fn open_shard(&self, path: &Path, slot: u8, id: &str) -> Result<File> {
        let mut file = File::open(path)?;
        if !self.verified.borrow().contains(&slot) {
            let mut digest = Sha256::new();
            std::io::copy(&mut file, &mut digest)?;
            anyhow::ensure!(
                format!("{:x}", digest.finalize()) == id,
                "checksum mismatch"
            );
            self.verified.borrow_mut().insert(slot);
        }
        Ok(file)
    }

    pub fn load(&self, index: &Index, files: &mut [FileState]) -> Result<()> {
        let mut handles = BTreeMap::<u8, File>::new();
        for file in files.iter_mut().filter(|file| file.packed_size != 0) {
            let slot = shard(&file.path);
            let id = index
                .get(&slot)
                .context("missing request shard ID in ledger.json")
                .map_err(ReadError)?;
            let path = self.shard_path(slot, id)?;
            (|| {
                let handle = match handles.entry(slot) {
                    std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                    std::collections::btree_map::Entry::Vacant(entry) => {
                        entry.insert(self.open_shard(&path, slot, id)?)
                    }
                };
                handle.seek(SeekFrom::Start(file.block_offset))?;
                let bytes = handle
                    .take(file.packed_size as u64)
                    .read_to_end(&mut file.packed)?;
                anyhow::ensure!(bytes == file.packed_size, "truncated request shard");
                Ok(())
            })()
            .with_context(|| format!("cannot read {}", path.display()))
            .map_err(ReadError)?;
        }
        Ok(())
    }

    pub fn write(
        &self,
        index: &mut Index,
        files: &mut [FileState],
        dirty: &BTreeSet<u8>,
    ) -> Result<()> {
        let mut buffers: BTreeMap<u8, Vec<u8>> =
            dirty.iter().map(|&slot| (slot, Vec::new())).collect();
        for file in files {
            if let Some(bytes) = buffers.get_mut(&shard(&file.path)) {
                file.block_offset = bytes.len() as u64;
                bytes.extend_from_slice(&file.packed);
            }
        }
        for (slot, bytes) in buffers {
            if bytes.is_empty() {
                index.remove(&slot);
                continue;
            }
            let id = format!("{:x}", Sha256::digest(&bytes));
            if index.get(&slot) != Some(&id) {
                fsx::write_private(&self.dir.join(filename(slot, &id)), &bytes)?;
                index.insert(slot, id);
            }
        }
        Ok(())
    }

    pub fn prune(&self, index: &Index) -> Result<()> {
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        let live: BTreeSet<_> = index.iter().map(|(&slot, id)| filename(slot, id)).collect();
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name();
            if let Some(name) = name.to_str().filter(|name| valid_name(name)) {
                if !live.contains(name) && entry.file_type()?.is_file() {
                    fs::remove_file(entry.path())?;
                }
            }
        }
        Ok(())
    }
}
