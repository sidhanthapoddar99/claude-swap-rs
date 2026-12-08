//! A compressed request block per log. Keep historical request sizes so
//! changed prices or account/space evidence can revalue existing usage.

use std::borrow::Cow;
use std::io::{BufReader, BufWriter, Write};

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use flate2::{read::DeflateDecoder, write::DeflateEncoder, Compression};
use serde::{de::DeserializeOwned, Deserialize, Serialize};

use crate::usage::tokens::{Kind, Speed, Tokens, Turn};

#[derive(Serialize, Deserialize)]
struct Request<'a>(
    Cow<'a, str>, // turn ID
    Cow<'a, str>, // session ID
    (i64, u32),   // UTC seconds and nanos
    Option<Cow<'a, str>>,
    Cow<'a, str>, // model
    Speed,
    [u64; 9],
    Option<u64>,
    bool, // subagent
);

impl<'a> From<&'a Turn> for Request<'a> {
    fn from(turn: &'a Turn) -> Self {
        let t = turn.tokens;
        Self(
            (&turn.turn_id).into(),
            (&turn.session_id).into(),
            (turn.time.timestamp(), turn.time.timestamp_subsec_nanos()),
            turn.cwd.as_deref().map(Cow::Borrowed),
            (&turn.model).into(),
            turn.speed,
            [
                t.input,
                t.output,
                t.cache_read,
                t.cache_write_5m,
                t.cache_write_1h,
                t.cache_write_30m,
                t.cache_write_12h,
                t.cache_write_unspecified,
                t.reasoning,
            ],
            turn.requests,
            turn.subagent,
        )
    }
}

impl Request<'_> {
    fn turn(self, agent: &str) -> Result<Turn> {
        let Self(id, session, (seconds, nanos), cwd, model, speed, counters, requests, subagent) =
            self;
        let [input, output, cache_read, cache_write_5m, cache_write_1h, cache_write_30m, cache_write_12h, cache_write_unspecified, reasoning] =
            counters;
        Ok(Turn {
            agent: agent.to_owned(),
            account: None,
            session_id: session.into_owned(),
            turn_id: id.into_owned(),
            time: DateTime::<Utc>::from_timestamp(seconds, nanos)
                .context("invalid cached usage timestamp")?,
            cwd: cwd.map(Cow::into_owned),
            model: model.into_owned(),
            speed,
            tokens: Tokens {
                input,
                output,
                cache_read,
                cache_write_5m,
                cache_write_1h,
                cache_write_30m,
                cache_write_12h,
                cache_write_unspecified,
                reasoning,
            },
            requests,
            subagent,
        })
    }
}

fn compress(write: impl FnOnce(&mut dyn Write) -> Result<()>) -> Result<Vec<u8>> {
    let encoder = DeflateEncoder::new(Vec::new(), Compression::new(5));
    let mut writer = BufWriter::new(encoder);
    write(&mut writer)?;
    Ok(writer.into_inner()?.finish()?)
}

fn decompress(bytes: &[u8]) -> BufReader<DeflateDecoder<&[u8]>> {
    BufReader::new(DeflateDecoder::new(bytes))
}

pub(super) fn write_manifest(manifest: &impl Serialize) -> Result<Vec<u8>> {
    compress(|writer| Ok(serde_json::to_writer(writer, manifest)?))
}

pub(super) fn read_manifest<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    Ok(serde_json::from_reader(decompress(bytes))?)
}

pub(super) fn encode(turns: &[Turn]) -> Result<Vec<u8>> {
    if turns.is_empty() {
        return Ok(Vec::new());
    }
    compress(|writer| {
        for turn in turns {
            serde_json::to_writer(&mut *writer, &Request::from(turn))?;
            writer.write_all(b"\n")?;
        }
        Ok(())
    })
}

pub(super) fn turns(kind: Kind, bytes: &[u8]) -> impl Iterator<Item = Result<Turn>> + '_ {
    let agent = kind.agent();
    serde_json::Deserializer::from_reader(decompress(bytes))
        .into_iter::<Request<'_>>()
        .map(move |item| item?.turn(agent.context("unexpected requests in usage metadata")?))
        .take_while(move |_| !bytes.is_empty())
}
