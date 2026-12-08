//! Cache the completed part of each log along with its parser state.

use std::collections::BTreeMap;
use std::fs::{self, File, Metadata};
use std::io::{BufRead, BufReader, ErrorKind, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::SystemTime;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::usage::tokens::{self, Kind, Parsed, Source};

use super::DailyRow;
use crate::{fsx, store::Registry};

const VERSION: u32 = 1;
const ANCHOR_BYTES: u64 = 4096;

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Cache {
    version: u32,
    pub files: Vec<FileState>,
    pub daily: Vec<DailyRow>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct FileState {
    pub path: PathBuf,
    pub kind: Kind,
    pub source: Source,
    stamp: Stamp,
    offset: u64,
    anchor: [u8; 32],
    pub parsed: Parsed,
    #[serde(default)]
    pub skipped_records: u64,
}

#[derive(PartialEq, Eq, Serialize, Deserialize)]
struct Stamp {
    identity: Option<(u64, u64)>,
    size: u64,
    modified: SystemTime,
}

impl Stamp {
    fn of(meta: &Metadata) -> Result<Self> {
        #[cfg(unix)]
        let identity = {
            use std::os::unix::fs::MetadataExt;
            Some((meta.dev(), meta.ino()))
        };
        #[cfg(not(unix))]
        let identity = None;
        Ok(Self {
            identity,
            size: meta.len(),
            modified: meta.modified()?,
        })
    }
}

fn anchor(file: &mut File, end: u64) -> Result<[u8; 32]> {
    let count = end.min(ANCHOR_BYTES);
    file.seek(SeekFrom::Start(end - count))?;
    let mut bytes = [0; ANCHOR_BYTES as usize];
    file.read_exact(&mut bytes[..count as usize])?;
    Ok(Sha256::digest(&bytes[..count as usize]).into())
}

fn read_jsonl(file: &mut File, state: &mut FileState, size: u64) -> Result<()> {
    file.seek(SeekFrom::Start(state.offset))?;
    let mut reader = BufReader::with_capacity(256 * 1024, file.take(size - state.offset));
    let mut line = Vec::new();
    loop {
        line.clear();
        let count = reader.read_until(b'\n', &mut line)?;
        if !line.ends_with(b"\n") {
            break;
        }
        if let Err(error) = state.parsed.line(state.kind, &state.path, &line) {
            match error.downcast_ref::<serde_json::Error>() {
                Some(json) if json.is_syntax() || json.is_eof() => {
                    // Agents can leave broken complete lines in old logs.
                    // Count them so neither scan nor report hides the gap.
                    state.skipped_records += 1;
                }
                _ => {
                    return Err(error)
                        .with_context(|| format!("invalid usage record at byte {}", state.offset))
                }
            }
        }
        state.offset += count as u64;
    }
    Ok(())
}

struct Job {
    path: PathBuf,
    kind: Kind,
    source: Source,
    stamp: Stamp,
    old: Option<FileState>,
}

impl Job {
    fn run(self) -> Result<Option<FileState>> {
        let Self {
            path,
            kind,
            source,
            stamp: _,
            old,
        } = self;
        let mut file = match File::open(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let stamp = Stamp::of(&file.metadata()?)?;
        let mut state = match old {
            Some(old)
                if kind.can_append()
                    && old.stamp.identity.is_some()
                    && old.stamp.identity == stamp.identity
                    && old.stamp.size < stamp.size
                    && anchor(&mut file, old.offset)? == old.anchor =>
            {
                FileState { source, ..old }
            }
            _ => FileState {
                path,
                kind,
                source,
                stamp: Stamp::of(&file.metadata()?)?,
                offset: 0,
                anchor: [0; 32],
                parsed: Parsed::default(),
                skipped_records: 0,
            },
        };
        if kind.document() {
            let mut bytes = Vec::new();
            file.take(stamp.size).read_to_end(&mut bytes)?;
            state.parsed.document(kind, &state.path, &bytes)?;
            state.offset = stamp.size;
        } else {
            read_jsonl(&mut file, &mut state, stamp.size)?;
            state.anchor = anchor(&mut file, state.offset)?;
        }
        state.stamp = stamp;
        Ok(Some(state))
    }
}

type Queue = Vec<Job>;

fn batch(queue: Queue) -> Result<Vec<FileState>> {
    queue
        .into_iter()
        .filter_map(|job| {
            let path = job.path.clone();
            job.run()
                .with_context(|| format!("scan {}", path.display()))
                .transpose()
        })
        .collect()
}

fn run(jobs: Vec<Job>) -> Result<Vec<FileState>> {
    // Multiple independent logs can be scanned at once. A report with only
    // one changed file doesn't create a pool.
    let threads = thread::available_parallelism()
        .map_or(1, usize::from)
        .min(6)
        .min(jobs.len());
    if threads < 2 {
        return batch(jobs);
    }
    let mut queues: Vec<Queue> = (0..threads).map(|_| Vec::new()).collect();
    let mut sizes = vec![0; threads];
    for job in jobs {
        let (i, size) = sizes
            .iter_mut()
            .enumerate()
            .min_by_key(|(_, size)| **size)
            .unwrap();
        *size += job
            .stamp
            .size
            .saturating_sub(job.old.as_ref().map_or(0, |old| old.offset));
        queues[i].push(job);
    }
    thread::scope(|scope| {
        let workers: Vec<_> = queues
            .into_iter()
            .map(|queue| scope.spawn(|| batch(queue)))
            .collect();
        let mut files = Vec::new();
        for worker in workers {
            files.extend(
                worker
                    .join()
                    .map_err(|_| anyhow::anyhow!("usage scanner panicked"))??,
            );
        }
        Ok(files)
    })
}

impl Cache {
    pub fn load(path: &Path) -> Result<Self> {
        Ok(fsx::read_json::<Self>(path)?
            .filter(|cache| cache.version == VERSION)
            .unwrap_or_default())
    }

    pub fn update(&mut self, registry: &Registry, force: bool) -> Result<(bool, usize)> {
        let mut prior = BTreeMap::new();
        if !force {
            prior.extend(
                self.files
                    .drain(..)
                    .map(|state| ((state.path.clone(), state.kind), state)),
            );
        } else {
            self.files.clear();
        }
        let mut changed = force;
        let mut jobs = Vec::new();
        for ((path, kind), source) in tokens::discover(registry)? {
            let meta = match fs::metadata(&path) {
                Ok(meta) => meta,
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Err(e) => return Err(e).with_context(|| format!("stat {}", path.display())),
            };
            let stamp = Stamp::of(&meta)?;
            let old = prior.remove(&(path.clone(), kind));
            match old {
                Some(mut old) if old.stamp == stamp => {
                    changed |= old.source != source;
                    old.source = source;
                    self.files.push(old);
                }
                _ => jobs.push(Job {
                    path,
                    kind,
                    source,
                    stamp,
                    old,
                }),
            }
        }
        let read = jobs.len();
        changed |= !prior.is_empty() || read > 0;
        jobs.sort_by_key(|job| std::cmp::Reverse(job.stamp.size));
        self.files.extend(run(jobs)?);
        self.files
            .sort_by(|a, b| (&a.path, a.kind).cmp(&(&b.path, b.kind)));
        self.version = VERSION;
        Ok((changed, read))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        fsx::write_private(path, &serde_json::to_vec(self)?)
    }
}
