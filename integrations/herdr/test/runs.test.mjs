import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { ownCall as agentsOwnCall } from "../mods/cswap-agents/decide.js";
import { ownCall as chromeOwnCall, Busy } from "../mods/cswap-chrome/runs.js";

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

test("the scanner counts top-level arguments only", () => {
  const src = 'ownCall(cx, () => hc(["a", "b"]), this);\n// ownCall(x)\nownCall(cx, f); "ownCall(y)"; a.ownCall(z)';
  assert.deepEqual(callsOf(src, "ownCall"), [{ line: 1, args: 3 }, { line: 3, args: 2 }]);
});

test("every ownCall in the mods names the view that owns the call", () => {
  const mods = new URL("../mods/", import.meta.url);
  const files = ["cswap-agents/main.js", "cswap-agents/spaces.js", "cswap-agents/machines.js", "cswap-chrome/main.js"];
  const unowned = [];
  for (const f of files) {
    for (const c of callsOf(readFileSync(new URL(f, mods), "utf8"), "ownCall")) {
      if (c.args < 3) unowned.push(`${f}:${c.line}`);
    }
  }
  assert.deepEqual(unowned, []);
});
