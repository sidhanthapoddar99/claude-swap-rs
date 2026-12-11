// The agents list's trace file, without a window:
//   node --test integrations/herdr/test/*.test.mjs
import { test } from "node:test";
import assert from "node:assert/strict";
import { TraceLog, traceLine, firstLine, appended, TRACE_LINES } from "../mods/cswap-agents/trace.js";

const at = Date.UTC(2026, 11, 11, 18, 47, 26, 5);

test("a trace line is the time, the event and its fields, empty ones left out", () => {
  assert.equal(
    traceLine(at, "cmd.start", { run: "mi0-abc", args: "herdr switch t2yq claude-1 --json", timeout: 120000, err: "", cmd: null }),
    '2026-12-11T18:47:26.005Z cmd.start run=mi0-abc args="herdr switch t2yq claude-1 --json" timeout=120000',
  );
  assert.equal(traceLine(at, "switch.take", { mine: false, says: 'a "b"=c' }), '2026-12-11T18:47:26.005Z switch.take mine=false says="a \\"b\\"=c"');
});

test("the first line of stderr, cut short", () => {
  assert.equal(firstLine("\n  cswap: t2yq is in the middle of a turn.\nmore"), "cswap: t2yq is in the middle of a turn.");
  assert.equal(firstLine(undefined), "");
  assert.equal(firstLine("x".repeat(300), 10).length, 10);
});

test("the file keeps its last lines", () => {
  assert.equal(appended(null, ["a"]), "a\n");
  assert.equal(appended("a\nb\n", ["c", "d"], 3), "b\nc\nd\n");
  const big = Array.from({ length: TRACE_LINES + 20 }, (_, i) => `l${i}`).join("\n");
  const kept = appended(big, ["last"]).trimEnd().split("\n");
  assert.equal(kept.length, TRACE_LINES);
  assert.equal(kept.at(-1), "last");
});

// A file in memory, written only if it still holds what was read.
function fakeIo({ folder = true } = {}) {
  const io = {
    text: null, folder, writes: 0,
    read: async () => io.text,
    write: async (text, old) => {
      if (!io.folder) throw new Error("no such folder");
      if (old !== io.text) throw new Error("stale snapshot");
      io.text = text; io.writes += 1; return null;
    },
    mkdir: async () => { io.folder = true; },
  };
  return io;
}

test("lines wait until written, and a write that fails keeps them", async () => {
  const io = fakeIo({ folder: false });
  const log = new TraceLog(io);
  log.add("one");
  // No folder yet: made once, then written.
  assert.equal(await log.flush(0), true);
  assert.equal(io.text, "one\n");
  assert.equal(log.due(0), false);
  // Someone else wrote in between: kept, and written next time.
  log.add("two");
  const realRead = io.read;
  io.read = async () => { const t = await realRead(); io.text = `${io.text}other\n`; return t; };
  assert.equal(await log.flush(0), false);
  io.read = realRead;
  assert.equal(log.due(0), true);
  assert.equal(await log.flush(0), true);
  assert.equal(io.text, "one\nother\ntwo\n");
});

test("one write at a time; a write whose answer never comes stops blocking", async () => {
  const io = fakeIo();
  const log = new TraceLog(io, { lostMs: 1000 });
  log.add("one");
  // The first write's call is cancelled: its read never answers.
  const lost = log.flush(0, () => new Promise(() => {}));
  assert.equal(log.due(500), false);
  // Lines added meanwhile wait; after lostMs the next write takes them all.
  log.add("two");
  assert.equal(log.due(1000), true);
  assert.equal(await log.flush(1000), true);
  assert.equal(io.text, "one\ntwo\n");
  void lost;
});

test("only lines written are dropped", async () => {
  const io = fakeIo();
  const log = new TraceLog(io);
  log.add("one");
  let release;
  const gate = new Promise((r) => { release = r; });
  const p = log.flush(0, async (f) => { await gate; return f(); });
  // Added while the write is in flight: not part of it, kept.
  log.add("two");
  release();
  assert.equal(await p, true);
  assert.equal(io.text, "one\n");
  assert.equal(log.due(0), true);
  await log.flush(0);
  assert.equal(io.text, "one\ntwo\n");
});

test("a folder that cannot be made is tried again later, not at every write", async () => {
  const io = fakeIo({ folder: false });
  let tries = 0;
  io.mkdir = async () => { tries += 1; if (tries === 1) throw new Error("mkdir timed out"); io.folder = true; };
  const log = new TraceLog(io, { folderMs: 30000 });
  log.add("one");
  assert.equal(await log.flush(0), false);
  assert.equal(tries, 1);
  // Within the backoff: no new try, the lines wait.
  assert.equal(await log.flush(1000), false);
  assert.equal(tries, 1);
  assert.equal(log.due(1000), true);
  // After it: made, and written.
  assert.equal(await log.flush(30000), true);
  assert.equal(tries, 2);
  assert.equal(io.text, "one\n");
});

test("a folder removed later is made again", async () => {
  const io = fakeIo({ folder: false });
  const log = new TraceLog(io, { folderMs: 30000 });
  log.add("one");
  assert.equal(await log.flush(0), true);
  // Someone removes the logs folder while herdr runs.
  io.folder = false;
  io.text = null;
  log.add("two");
  assert.equal(await log.flush(40000), true);
  assert.equal(io.text, "two\n");
});
