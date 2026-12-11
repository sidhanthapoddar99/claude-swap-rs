// A trace of what the agents list asks of cswap, kept in a file so that a
// failure can be read afterwards instead of guessed: each command's start,
// the moment its program really starts, its exit code and the first line of
// its stderr, or how it failed (a timeout, cswap not found); and each switch
// request on its way from a menu or a dialog to the list, its busy row and
// how that row ended. One line each; the file keeps the last 500.
// `cswap herdr trace` prints it. No herdr imports: node tests load it.

export const TRACE_LINES = 500;

// A value as one word, quoted when it has spaces, quotes or `=` in it.
const word = (v) => {
  const s = typeof v === "string" ? v : JSON.stringify(v);
  return /^[^\s"=]+$/.test(s) ? s : JSON.stringify(s);
};

// One line: when, what happened, and key=value pairs (empty ones left out).
export function traceLine(at, event, fields = {}) {
  const parts = [new Date(at).toISOString(), event];
  for (const [k, v] of Object.entries(fields)) {
    if (v === undefined || v === null || v === "") continue;
    parts.push(`${k}=${word(v)}`);
  }
  return parts.join(" ");
}

// The first line of a program's stderr or an error, cut short.
export function firstLine(text, max = 200) {
  const line = String(text ?? "").split("\n").map((s) => s.trim()).find(Boolean) ?? "";
  return line.length > max ? `${line.slice(0, max - 1)}…` : line;
}

// The file `old` (null when there is none) with `lines` added, keeping the
// last `keep` lines.
export function appended(old, lines, keep = TRACE_LINES) {
  const all = (old ?? "").split("\n").filter(Boolean).concat(lines);
  return `${all.slice(-keep).join("\n")}\n`;
}

// Lines wait in memory, shared by every copy of the mod (module code is),
// and the list writes them to the file. `io` reads the file (null when it
// is not there), writes it if it still holds what was read, and makes its
// folder. One write at a time. A write whose answer never comes, because
// the copy it ran in closed, stops blocking the next after `lostMs`, and
// its lines are written then. Lines are dropped only once written, or when
// more than `max` wait. A write that finds no file and fails makes the
// folder and tries once more, at most once every `folderMs`: a folder that
// could not be made, or was removed later, is made at a later write.
export class TraceLog {
  constructor(io, { keep = TRACE_LINES, lostMs = 10000, max = 2000, folderMs = 30000 } = {}) {
    this.io = io;
    this.keep = keep;
    this.lostMs = lostMs;
    this.max = max;
    this.folderMs = folderMs;
    this.lines = [];
    this.count = 0;
    this.flushing = null;
    this.folderAt = -Infinity;
  }

  add(text) {
    this.lines.push({ n: ++this.count, text });
    if (this.lines.length > this.max) this.lines.splice(0, this.lines.length - this.max);
  }

  // Lines wait, and no write is in flight (or the one in flight is lost).
  due(now = Date.now()) {
    return this.lines.length > 0 && !(this.flushing && now - this.flushing.since < this.lostMs);
  }

  // Write the waiting lines. `start(f)` runs `f`, which starts one file or
  // program call, in a call that a closing copy cannot cancel (ownCall).
  // True when they were written.
  async flush(now = Date.now(), start = (f) => f()) {
    if (!this.due(now)) return false;
    const mine = { since: now };
    this.flushing = mine;
    const batch = this.lines.slice();
    const last = batch[batch.length - 1].n;
    const text = (old) => appended(old, batch.map((l) => l.text), this.keep);
    try {
      let old = await start(() => this.io.read());
      try {
        await start(() => this.io.write(text(old), old));
      } catch (e) {
        // No file and no write: the folder may be missing. Make it and try
        // again, but not more than once every folderMs.
        if (old !== null || now - this.folderAt < this.folderMs) throw e;
        this.folderAt = now;
        await start(() => this.io.mkdir());
        old = await start(() => this.io.read());
        await start(() => this.io.write(text(old), old));
      }
      this.lines = this.lines.filter((l) => l.n > last);
      return true;
    } catch {
      // Kept for the next write.
      return false;
    } finally {
      if (this.flushing === mine) this.flushing = null;
    }
  }
}
