import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { FOOTER_PX } from "../mods/cswap-chrome/dashboards.js";
import { ownCall as agentsOwnCall } from "../mods/cswap-agents/decide.js";
import { ownCall as chromeOwnCall, Busy, RETRY_MS, TRIES, countTries, dueRows, elsewhere, restoreWithRetries, triedOut } from "../mods/cswap-chrome/runs.js";

// A cx whose timer callbacks run as calls of its own copy: `inside` says
// whether code is running in one now, and `held` holds the callbacks until
// the test lets them run.
function fakeCx() {
  const cx = {
    inside: false,
    held: [],
    owners: [],
    timer: { after: (ms, f, opts) => { cx.owners.push(opts?.owner); cx.held.push(() => { cx.inside = true; try { f(cx); } finally { cx.inside = false; } }); return { cancel() {} }; } },
    flush() { for (const f of cx.held.splice(0)) f(); },
  };
  return cx;
}

for (const [name, ownCall] of [["cswap-agents", agentsOwnCall], ["cswap-chrome", chromeOwnCall]]) {
  test(`${name}: ownCall starts the program inside a call of the copy's own`, async () => {
    const cx = fakeCx();
    const started = [];
    const p = ownCall(cx, () => { started.push(cx.inside); return Promise.resolve({ code: 0 }); });
    // Nothing starts in the caller's call.
    assert.deepEqual(started, []);
    cx.flush();
    assert.deepEqual(started, [true]);
    assert.deepEqual(await p, { code: 0 });
    // A program that cannot start rejects, as exec does.
    const bad = ownCall(cx, () => { throw new Error("not installed"); });
    cx.flush();
    await assert.rejects(bad, /not installed/);
    // The call belongs to the view named, not to whichever view runs now.
    const view = { name: "the list" };
    const owned = ownCall(cx, () => Promise.resolve({ code: 0 }), view);
    cx.flush();
    await owned;
    assert.deepEqual(cx.owners, [undefined, undefined, view]);
  });
}

test("a busy flag ends with its run, or at its deadline when the answer never comes", () => {
  const busy = new Busy();
  const first = busy.start("save", 1000, 0);
  assert.ok(first);
  assert.equal(busy.has("save", 500), true);
  // One at a time.
  assert.equal(busy.start("save", 1000, 500), null);
  // Other work is its own.
  assert.ok(busy.start("path", 1000, 500));
  // The answer never came: the flag is free at the deadline.
  assert.equal(busy.has("save", 1000), false);
  const second = busy.start("save", 1000, 1000);
  assert.ok(second);
  // The first run's late end does not free the second's flag.
  busy.end("save", first);
  assert.equal(busy.has("save", 1500), true);
  busy.end("save", second);
  assert.equal(busy.has("save", 1500), false);
});

// The calls of `name(` in JavaScript source, each with its line and its
// number of top-level arguments. Strings and comments are skipped.
function callsOf(src, name) {
  const code = new Array(src.length).fill(true);
  for (let j = 0; j < src.length;) {
    const c = src[j];
    let k = -1;
    if (src.startsWith("//", j)) { k = src.indexOf("\n", j); if (k < 0) k = src.length; }
    else if (src.startsWith("/*", j)) { k = src.indexOf("*/", j + 2); k = k < 0 ? src.length : k + 2; }
    else if (c === "'" || c === '"' || c === "`") {
      k = j + 1;
      while (k < src.length && src[k] !== c) k += src[k] === "\\" ? 2 : 1;
      k += 1;
    }
    if (k < 0) { j += 1; continue; }
    for (let x = j; x < Math.min(k, src.length); x++) code[x] = false;
    j = k;
  }
  const found = [];
  const re = new RegExp(`(?<![\\w.$])${name}\\(`, "g");
  for (const m of src.matchAll(re)) {
    if (!code[m.index]) continue;
    let depth = 1, k = m.index + m[0].length, commas = 0, empty = true;
    for (; k < src.length && depth; k++) {
      if (!code[k]) { empty = false; continue; }
      const ch = src[k];
      if ("([{".includes(ch)) depth += 1;
      else if (")]}".includes(ch)) depth -= 1;
      else if (ch === "," && depth === 1) commas += 1;
      if (depth && !/\s/.test(ch)) empty = false;
    }
    found.push({ line: src.slice(0, m.index).split("\n").length, args: empty ? 0 : commas + 1 });
  }
  return found;
}

test("the layout gives the footer the height it needs without fastgate", () => {
  const layout = JSON.parse(readFileSync(new URL("../layouts/cswap.json", import.meta.url), "utf8"));
  const find = (node) => (node.id === "sidebar-footer" ? node : (node.children ?? []).map(find).find(Boolean));
  assert.equal(find(layout).size.px, FOOTER_PX);
});

test("the scanner counts top-level arguments only", () => {
  const src = 'ownCall(cx, () => hc(["a", "b"]), this);\n// ownCall(x)\nownCall(cx, f); "ownCall(y)"; a.ownCall(z)';
  assert.deepEqual(callsOf(src, "ownCall"), [{ line: 1, args: 3 }, { line: 3, args: 2 }]);
});

test("every ownCall in the mods names the view that owns the call", () => {
  const mods = new URL("../mods/", import.meta.url);
  const files = ["cswap-agents/main.js", "cswap-agents/spaces.js", "cswap-agents/machines.js", "cswap-agents/restore.js", "cswap-chrome/main.js"];
  const unowned = [];
  for (const f of files) {
    for (const c of callsOf(readFileSync(new URL(f, mods), "utf8"), "ownCall")) {
      if (c.args < 3) unowned.push(`${f}:${c.line}`);
    }
  }
  assert.deepEqual(unowned, []);
});

test("startup retries only unconfirmed launches and keeps the other outcomes", async () => {
  const calls = [], delays = [];
  const rows = await restoreWithRetries(async only => {
    calls.push(only);
    if (calls.length === 1) throw new Error("core reconnecting");
    if (calls.length === 2) return [
      { terminal: "t1", did: "run" },
      { terminal: "t2", did: "failed" },
      { terminal: "t3", did: "skipped", why: "folder gone" },
      { terminal: "t4", did: "typed", started: false },
    ];
    return only.map(terminal => ({ terminal, did: "typed", started: true }));
  }, async ms => { delays.push(ms); }, ["t1", "t2", "t3", "t4"]);
  assert.deepEqual(calls, [["t1", "t2", "t3", "t4"], ["t1", "t2", "t3", "t4"], ["t2", "t4"]]);
  assert.deepEqual(delays, [2000, 8000]);
  assert.deepEqual(rows.map(row => row.did), ["run", "typed", "skipped", "typed"]);
  assert.equal(rows[2].why, "folder gone");
});

test("startup gives up after three attempts, including malformed results", async () => {
  let tries = 0;
  await assert.rejects(restoreWithRetries(async () => { tries++; }, async () => {}, ["t7"]), /restore plan/);
  assert.equal(tries, 3);
  tries = 0;
  const failed = [{ terminal: "t7", did: "failed", why: "ended" }];
  assert.deepEqual(await restoreWithRetries(async () => { tries++; return failed; }, async () => {}, ["t7"]), failed);
  assert.equal(tries, 3);
});

test("an agent that waits is tried three times, later each time, and anew after another stop", () => {
  const waits = (terminal, since = 100) => ({ agent: "claude", session: `s-${terminal}`, terminal, waiting_since: since });
  const runs = { agent: "claude", session: "s-t9", terminal: "t9" };
  const rows = [waits("t7"), waits("t8"), runs];
  const names = (tries, now, of = rows) => dueRows(of, tries, now).map(row => row.terminal);
  assert.deepEqual(names({}, 0), ["t7", "t8"], "never one that runs");
  assert.deepEqual(dueRows(undefined, {}), [], "a cswap that failed lists none");

  let now = 0, tries = {};
  for (let n = 1; n <= TRIES; n++) {
    // t8 is back after the first try.
    const saved = n === 1 ? rows : [waits("t7"), runs];
    assert.deepEqual(names(tries, now, saved), n === 1 ? ["t7", "t8"] : ["t7"], `try ${n}`);
    tries = countTries(saved, tries, dueRows(saved, tries, now), now);
    assert.equal(triedOut(waits("t7"), tries), n === TRIES);
    // Not again at the next check, a minute later.
    assert.deepEqual(names(tries, now + 60000, [waits("t7")]), []);
    now += RETRY_MS[n - 1] ?? 1e12;
  }
  assert.deepEqual(names(tries, now, [waits("t7")]), []);
  // Nothing is kept of t8, and only another stop gives new tries.
  assert.equal(Object.keys(tries).length, 1);
  assert.deepEqual(names(tries, now, [{ ...waits("t7"), terminal: "t7#saved" }]), []);
  assert.deepEqual(names(tries, now, [waits("t7", 200)]), ["t7"]);
});

test("the window restores only when cswap's login service does not", async () => {
  // A save reply's restore_by and a restore reply's claimed_by.
  assert.equal(elsewhere(null), false);
  assert.equal(elsewhere(undefined), false);
  assert.equal(elsewhere("window"), false);
  assert.equal(elsewhere("service"), true);
  // A restore that gave way ends the tries at once: nothing was started.
  let calls = 0;
  const rows = await restoreWithRetries(async () => { calls += 1; return []; }, async () => {}, ["t1", "t2"]);
  assert.deepEqual(rows, []);
  assert.equal(calls, 1);
});

test("the footer passes --claim window and leaves the restore to the service", () => {
  const main = readFileSync(new URL("../mods/cswap-chrome/main.js", import.meta.url), "utf8");
  assert.match(main, /"--asleep", "--claim", "window", "--json"/);
  assert.match(main, /!elsewhere\(s\.restore_by\) && this\.restoreAsleep\(cx\)/);
  // A restore that gave way counts no try and says nothing.
  assert.match(main, /if \(!gaveWay\) \{\s*const now = countTries/);
});

test("the plain terminals a restore brought back make one toast", async () => {
  const { plainToast } = await import("../mods/cswap-chrome/runs.js");
  assert.equal(plainToast([]), null);
  // Back already, or skipped while herdr brings it back: nothing to say.
  assert.equal(plainToast([{ did: "there" }, { did: "skipped", why: "herdr is still bringing it back", waiting: true }]), null);
  assert.equal(plainToast([{ did: "skipped", why: "it is set not to come back", policy: "none" }]), null);
  assert.equal(plainToast([{ did: "skipped", why: "its folder is gone: /x", policy: "shell" }]).title, "1 terminal not restored");
  assert.deepEqual(plainToast([{ did: "run" }, { did: "typed" }]), {
    title: "2 terminals back", body: "Each in its folder, as before the stop of herdr.", level: "success",
  });
  assert.equal(plainToast([{ did: "run", note: "its command was not saved: x" }]).level, "warning");
  assert.deepEqual(plainToast([{ did: "there", terminal: "t6", note: "its command was not saved: x" }]), {
    title: "t6 is back as a shell", body: "its command was not saved: x", level: "warning",
  });
  assert.equal(plainToast([{ did: "there", terminal: "t6", label: "secret", note: "x" }]).title, "secret is back as a shell", "the name the list shows");
  assert.deepEqual(plainToast([{ did: "run" }, { did: "failed", why: "its folder is gone: /x" }]), {
    title: "1 terminal back, 1 not", body: "its folder is gone: /x", level: "error",
  });
});

test("plain terminals are tried again a minute apart, three times at most", async () => {
  const { plainDue, PLAIN_GAP_MS, PLAIN_TRIES } = await import("../mods/cswap-chrome/runs.js");
  assert.equal(plainDue(null, 0), true);
  assert.equal(plainDue({ n: 1, at: 1000 }, 1000 + PLAIN_GAP_MS - 1), false);
  assert.equal(plainDue({ n: 1, at: 1000 }, 1000 + PLAIN_GAP_MS), true);
  assert.equal(plainDue({ n: PLAIN_TRIES, at: 0 }, 10 * PLAIN_GAP_MS), false);
});
