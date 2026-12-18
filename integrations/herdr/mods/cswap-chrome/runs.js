// How the footer runs its work. No herdr imports: node tests load it.

// Starts `fn`, which starts one program (exec, hc), at the top of a call
// that the copy owning `cx` makes: a timer of its own. herdr ties a program
// to the call that is running when it starts, and code after an await may
// run inside another copy's call, such as the restore dialog. Closing that
// copy cancels the program's answer and leaves it pending for good. Gives
// back what `fn` gives. The same as cswap-agents/decide.js ownCall, as mods
// cannot import from each other; the tests hold both.
//
// `owner`, when given, is the view that owns the call. Without it herdr
// gives the timer to the view whose call is running when ownCall runs,
// which after an await may be a popup that is closing, and a closed owner
// drops the timer: the program never starts and its promise never settles.
export function ownCall(cx, fn, owner) {
  return new Promise((resolve, reject) => {
    cx.timer.after(0, () => {
      try { resolve(fn()); } catch (e) { reject(e); }
    }, owner === undefined ? undefined : { owner });
  });
}

// Work in flight, by name, each with a deadline: work whose answer never
// comes frees its name at the deadline, and a late end never frees a newer
// run's.
export class Busy {
  constructor() {
    this.runs = new Map();
  }

  // A new run of `key` for at most `ms`, or null while one is in flight.
  start(key, ms, now = Date.now()) {
    if (this.has(key, now)) return null;
    const run = { until: now + ms };
    this.runs.set(key, run);
    return run;
  }

  end(key, run) {
    if (this.runs.get(key) === run) this.runs.delete(key);
  }

  has(key, now = Date.now()) {
    return (this.runs.get(key)?.until ?? 0) > now;
  }
}

// Restore the agents in `only`, by their saved terminals. A partial restore
// writes down the agents still missing. Retry just those launches, leaving
// skips (e.g. a missing folder) for a later try (dueRows) or the user.
export async function restoreWithRetries(restore, wait, only) {
  const results = new Map();
  const delays = [0, 2000, 8000];
  for (const delay of delays) {
    if (delay) await wait(delay);
    try {
      const rows = await restore(only);
      if (!Array.isArray(rows)) throw new Error("cswap did not return a restore plan");
      for (const row of rows) results.set(row.terminal, row);
      only = rows.filter(row => row.did === "failed" || (row.did === "typed" && !row.started))
        .map(row => row.terminal);
      if (!only.length) break;
    } catch (error) {
      if (delay === delays[delays.length - 1]) throw error;
    }
  }
  return [...results.values()];
}

// Who restores the agents that wait after a start of herdr: cswap's login
// service (`cswap herdr service`) or this window, never both. cswap keeps a
// claim per start of herdr's core; a save reply names who has it
// (`restore_by`), and a restore run with `--claim window` gives way when the
// service has it (`claimed_by`). Is that someone else?
export const elsewhere = (by) => by != null && by !== "window";

// The automatic restore after a stop tries each agent that waits this many
// times, on the footer's checks: at once, then no sooner than this long after
// the try before. After the last it is left to the Restore dialog.
export const RETRY_MS = [2 * 60000, 10 * 60000];
export const TRIES = RETRY_MS.length + 1;

// One agent's wait: a later stop gives it a new `waiting_since`, and so new
// tries. Saves in between change neither.
const waitOf = (row) => `${row.agent}:${row.session ?? row.terminal}@${row.waiting_since}`;

// The rows of a save reply to restore now. `tries`: `{ wait: { n, at } }`,
// how often each was tried and when last (ms).
export function dueRows(rows, tries, now = Date.now()) {
  return (rows ?? []).filter((row) => {
    if (row.waiting_since == null) return false;
    const was = tries[waitOf(row)];
    return !was || (was.n < TRIES && now - was.at >= RETRY_MS[was.n - 1]);
  });
}

// `tries` after `due` was tried. Every row counts, also one that came back: a
// save that does not see it yet must not start it over and over. A wait that
// ended (not in `rows`) is dropped.
export function countTries(rows, tries, due, now = Date.now()) {
  const next = {};
  for (const row of rows) {
    const wait = waitOf(row);
    if (row.waiting_since != null && tries[wait]) next[wait] = tries[wait];
  }
  for (const row of due) next[waitOf(row)] = { n: (tries[waitOf(row)]?.n ?? 0) + 1, at: now };
  return next;
}

// Was that the last automatic try of `row`?
export const triedOut = (row, tries) => (tries[waitOf(row)]?.n ?? 0) >= TRIES;

// Plain terminals after a stop of herdr come back whatever the sleep
// settings say: a shell, or a command typed once. Tries per window, so one
// that can never come back is not tried forever; herdr brings a kept one
// back by itself, and cswap skips it until then.
export const PLAIN_TRIES = 3;
export const PLAIN_GAP_MS = 60000;

// Is a try for the plain terminals due? `tries`: { n, at } of this window's
// tries so far, or null.
export function plainDue(tries, now) {
  if (!tries) return true;
  return tries.n < PLAIN_TRIES && now - tries.at >= PLAIN_GAP_MS;
}

// The toast for the plain rows of `restore --json`: what came back (not
// what was there already) and what did not, or why one came back as a shell.
// Null when there is nothing to say.
export function plainToast(rows) {
  const back = rows.filter((r) => r.did === "run" || r.did === "typed").length;
  // Not back for good: a failure, or a skip such as a folder that is gone.
  // A kept one herdr brings back is still to come, and is tried again.
  const failed = rows.filter((r) => r.did === "failed" || (r.did === "skipped" && !r.waiting && r.policy !== "none"));
  const noted = rows.find((r) => r.note);
  const terms = (n) => `${n} terminal${n === 1 ? "" : "s"}`;
  if (failed.length) {
    return {
      title: back ? `${terms(back)} back, ${failed.length} not` : `${terms(failed.length)} not restored`,
      body: failed[0].why ?? "cswap could not start it again.",
      level: "error",
    };
  }
  // A terminal back in place as a shell, its command kept out of the save.
  if (!back) return noted ? { title: `${noted.label || noted.name || noted.terminal || "A terminal"} is back as a shell`, body: noted.note, level: "warning" } : null;
  return {
    title: `${terms(back)} back`,
    body: noted ? noted.note : "Each in its folder, as before the stop of herdr.",
    level: noted ? "warning" : "success",
  };
}
