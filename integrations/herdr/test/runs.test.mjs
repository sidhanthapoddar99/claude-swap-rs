import { test } from "node:test";
import assert from "node:assert/strict";
import { ownCall as agentsOwnCall } from "../mods/cswap-agents/decide.js";
import { ownCall as chromeOwnCall, Busy } from "../mods/cswap-chrome/runs.js";

// A cx whose timer callbacks run as calls of its own copy: `inside` says
// whether code is running in one now, and `held` holds the callbacks until
// the test lets them run.
function fakeCx() {
  const cx = {
    inside: false,
    held: [],
    timer: { after: (ms, f) => { cx.held.push(() => { cx.inside = true; try { f(cx); } finally { cx.inside = false; } }); return { cancel() {} }; } },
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
