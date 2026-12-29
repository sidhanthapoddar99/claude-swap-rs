//! Cache the completed part of each log along with its parser state.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File, Metadata};
use std::io::{BufRead, BufReader, ErrorKind, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::SystemTime;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::usage::prices;
use crate::usage::tokens::{self, Kind, Parsed, Source, Turn};

use super::{
    attribution::sightings::SavedByAgent, blocks, calendar::Timezone, packed, CycleTotals, Daily,
};
use crate::{fsx, store::Registry};

const FORMAT: &[u8] = b"cswap usage ledger 4\n";
/// Raise it when a parser keeps more of a log than before. The next read then
/// goes through every log again, and keeps the account evidence it has. A
/// changed `FORMAT` would drop that too.
const PARSER: u8 = 1;
const ANCHOR_BYTES: u64 = 4096;

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Cache {
    pub inputs: Inputs,
    pub files: Vec<FileState>,
    pub daily: Daily,
    pub blocks: blocks::Index,
    #[serde(default)]
    pub cycle_totals: Option<CycleTotals>,
    #[serde(default)]
    pub saved_sightings: SavedByAgent,
    /// The `PARSER` that read the logs.
    #[serde(default)]
    parser: u8,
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
    pub requests: usize,
    pub packed_size: usize,
    pub block_offset: u64,
    #[serde(skip)]
    pub packed: Vec<u8>,
    #[serde(default)]
    pub skipped_records: u64,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Stamp {
    identity: Option<(u64, u64)>,
    size: u64,
    modified: SystemTime,
}

impl Stamp {
    pub fn read(path: &Path) -> Result<Option<Self>> {
        metadata(path)?.as_ref().map(Self::of).transpose()
    }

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

#[derive(Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Inputs {
    prices: Option<Stamp>,
    #[serde(default)]
    models_dev: [u8; 32],
    pub spaces: [u8; 32],
    timezone: Timezone,
    identities: Vec<(String, String)>,
    pricing_snapshot: String,
    #[serde(default)]
    attribution_version: u8,
    #[serde(default)]
    price_rules: u8,
}

impl Inputs {
    pub fn read(dir: &Path, registry: &Registry, spaces: [u8; 32]) -> Result<Self> {
        // A change of place rebuilds the ledger. An account whose workspace
        // is not known is recorded with none, apart from a root alias left out.
        let logins = super::attribution::codex_logins(registry);
        let identities = logins
            .workspaces
            .into_iter()
            .flat_map(|(id, keys)| keys.into_iter().map(move |key| (key, id.to_owned())))
            .chain(logins.unknown.into_iter().map(|key| (key, String::new())))
            .collect();
        Ok(Self {
            prices: Stamp::read(&prices::path(dir))?,
            models_dev: prices::models_dev::fingerprint(dir)?,
            spaces,
            timezone: Timezone::local()?,
            identities,
            pricing_snapshot: prices::SNAPSHOT.to_owned(),
            attribution_version: 4,
            price_rules: 4,
        })
    }
}

fn metadata(path: &Path) -> Result<Option<Metadata>> {
    match fs::metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("stat {}", path.display())),
    }
}

pub(super) type Inventory = BTreeMap<(PathBuf, Kind), (Source, Stamp)>;

pub(super) fn inventory(registry: &Registry) -> Result<Inventory> {
    let mut files = Inventory::new();
    for ((path, kind), source) in tokens::discover(registry)? {
        if let Some(meta) = metadata(&path)? {
            files.insert((path, kind), (source, Stamp::of(&meta)?));
        }
    }
    Ok(files)
}

impl FileState {
    pub fn turns(&self) -> impl Iterator<Item = Result<Turn>> + '_ {
        packed::turns(self.kind, &self.packed)
    }

    fn set_turns(&mut self, turns: &[Turn]) -> Result<()> {
        self.packed = packed::encode(turns)?;
        self.packed_size = self.packed.len();
        self.requests = turns.len();
        Ok(())
    }
}

/// Keep every distinct Claude message within one file, including the last
/// version of a message that reappears after another message. Other vendors
/// already emit one entry per request, or replace a whole snapshot.
struct Requests {
    turns: Vec<Turn>,
    claude: Option<HashMap<String, usize>>,
}

impl Requests {
    fn new(kind: Kind, turns: impl Iterator<Item = Result<Turn>>) -> Result<Self> {
        let mut requests = Self {
            turns: Vec::new(),
            claude: (kind == Kind::Claude).then(HashMap::new),
        };
        for turn in turns {
            requests.push(turn?);
        }
        Ok(requests)
    }

    fn push(&mut self, turn: Turn) {
        if let Some(keys) = &mut self.claude {
            if let Some(&index) = keys.get(&turn.turn_id) {
                if turn.tokens.total() != 0 || self.turns[index].tokens.total() == 0 {
                    self.turns[index] = turn;
                }
                return;
            }
            keys.insert(turn.turn_id.clone(), self.turns.len());
        }
        self.turns.push(turn);
    }
}

fn anchor(file: &mut File, end: u64) -> Result<[u8; 32]> {
    let count = end.min(ANCHOR_BYTES);
    file.seek(SeekFrom::Start(end - count))?;
    let mut bytes = [0; ANCHOR_BYTES as usize];
    file.read_exact(&mut bytes[..count as usize])?;
    Ok(Sha256::digest(&bytes[..count as usize]).into())
}

fn read_jsonl(
    file: &mut File,
    state: &mut FileState,
    size: u64,
    turns: &mut Requests,
) -> Result<()> {
    file.seek(SeekFrom::Start(state.offset))?;
    let mut reader = BufReader::with_capacity(256 * 1024, file.take(size - state.offset));
    let mut line = Vec::new();
    loop {
        line.clear();
        let count = reader.read_until(b'\n', &mut line)?;
        if !line.ends_with(b"\n") {
            break;
        }
        match state.parsed.line(state.kind, &state.path, &line) {
            Ok(Some(turn)) => turns.push(turn),
            Ok(None) => {}
            // The parser only sees one record at a time. A bad payload
            // cannot stop the other usage sources from being reported.
            Err(_) => state.skipped_records += 1,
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
                requests: 0,
                packed_size: 0,
                block_offset: 0,
                packed: Vec::new(),
            },
        };
        let turns = if kind.document() {
            let mut bytes = Vec::new();
            file.take(stamp.size).read_to_end(&mut bytes)?;
            let turns = match state.parsed.document(kind, &state.path, &bytes) {
                Ok((turns, skipped)) => {
                    state.skipped_records += skipped;
                    turns
                }
                Err(_) => {
                    state.skipped_records += 1;
                    Vec::new()
                }
            };
            state.offset = stamp.size;
            turns
        } else {
            let mut turns = Requests::new(kind, state.turns())?;
            read_jsonl(&mut file, &mut state, stamp.size, &mut turns)?;
            state.anchor = anchor(&mut file, state.offset)?;
            turns.turns
        };
        state.set_turns(&turns)?;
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
    // Limit the number of simultaneous transcript buffers. A report with
    // only one changed file doesn't create a pool.
    let threads = thread::available_parallelism()
        .map_or(1, usize::from)
        .min(2)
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
    /// Read only the manifest. Never deserialize the request blocks on an
    /// unchanged report. The old all-JSON ledger is rebuilt from source logs.
    pub fn load(path: &Path) -> Result<Self> {
        let file = match File::open(path) {
            Ok(file) => file,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e).context("cannot open usage ledger"),
        };
        let mut reader = BufReader::new(file);
        let mut format = [0; FORMAT.len()];
        match reader.read_exact(&mut format) {
            Ok(()) if format == FORMAT => {}
            Ok(()) => anyhow::bail!("unrecognized usage ledger format"),
            Err(e) => return Err(e).context("cannot read usage ledger header"),
        }
        let mut length = [0; 8];
        reader.read_exact(&mut length)?;
        let length = u64::from_le_bytes(length);
        let mut manifest = Vec::new();
        reader.by_ref().take(length).read_to_end(&mut manifest)?;
        anyhow::ensure!(
            manifest.len() as u64 == length,
            "truncated usage ledger manifest"
        );
        let cache = packed::read_manifest(&manifest).context("invalid usage ledger manifest")?;
        Ok(cache)
    }

    /// Did an older parser read these logs?
    pub fn outdated(&self) -> bool {
        self.parser != PARSER
    }

    pub fn matches(&self, inventory: &Inventory) -> bool {
        self.files.len() == inventory.len()
            && self
                .files
                .iter()
                .zip(inventory)
                .all(|(file, ((path, kind), (source, stamp)))| {
                    (&file.path, file.kind, &file.source, &file.stamp)
                        == (path, *kind, source, stamp)
                })
    }

    pub fn update(&mut self, inventory: Inventory, force: bool) -> Result<(usize, BTreeSet<u8>)> {
        let mut dirty = BTreeSet::new();
        let mut prior: BTreeMap<_, _> = self
            .files
            .drain(..)
            .map(|state| ((state.path.clone(), state.kind), state))
            .collect();
        if force {
            dirty.extend(self.blocks.keys().copied());
            prior.clear();
            self.parser = PARSER;
        }
        let mut jobs = Vec::new();
        for ((path, kind), (source, stamp)) in inventory {
            let old = prior.remove(&(path.clone(), kind));
            match old {
                Some(mut old) if old.stamp == stamp => {
                    old.source = source;
                    self.files.push(old);
                }
                _ => {
                    dirty.insert(blocks::shard(&path));
                    jobs.push(Job {
                        path,
                        kind,
                        source,
                        stamp,
                        old,
                    });
                }
            }
        }
        let read = jobs.len();
        dirty.extend(prior.keys().map(|(path, _)| blocks::shard(path)));
        drop(prior);
        jobs.sort_by_key(|job| std::cmp::Reverse(job.stamp.size));
        self.files.extend(run(jobs)?);
        self.files
            .sort_by(|a, b| (&a.path, a.kind).cmp(&(&b.path, b.kind)));
        Ok((read, dirty))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let manifest = packed::write_manifest(self)?;
        let mut data = Vec::with_capacity(FORMAT.len() + 8 + manifest.len());
        data.extend_from_slice(FORMAT);
        data.extend_from_slice(&(manifest.len() as u64).to_le_bytes());
        data.extend_from_slice(&manifest);
        fsx::write_private(path, &data)
    }
}

/// Drop from a saved ledger what the parser before `PARSER` did not keep.
#[cfg(test)]
pub(super) fn as_an_older_parser_left_it(path: &Path) {
    let mut cache = Cache::load(path).unwrap();
    cache.parser = PARSER - 1;
    for file in &mut cache.files {
        file.parsed = Parsed::default();
    }
    cache.save(path).unwrap();
}
