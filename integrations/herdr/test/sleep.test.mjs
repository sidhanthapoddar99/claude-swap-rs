// Which agents the footer's timer puts to sleep, without a window:
//   node --test integrations/herdr/test/*.test.mjs
import { test } from "node:test";
import assert from "node:assert/strict";
import { ASLEEP, PINS, dueToSleep, restored, movedPins, startupToast } from "../mods/cswap-chrome/sleep.js";
import { ASLEEP as LIST_ASLEEP, PINS as LIST_PINS } from "../mods/cswap-agents/decide.js";
import * as dialog from "../mods/cswap-agents/restore-rows.js";

const now = 1_800_000_000_000;
const MIN = 60000;
const policy = { auto_sleep_minutes: 30, keep_pinned_awake: true };
const agent = (address, extra = {}) => ({ address, state: "live", status: "idle", program: { agent: true }, labels: {}, ...extra });
// Every agent was last active an hour ago, unless `lastActive` says else.
const due = (all, extra = {}) => dueToSleep({
  all, policy, now, ...extra,
  lastActive: new Map([...all.map(k => [k.address, now - 60 * MIN]), ...(extra.lastActive ?? [])]),
});

test("the footer reads the labels and pins the agents list writes", () => {
  assert.equal(ASLEEP, LIST_ASLEEP);
  assert.equal(PINS, LIST_PINS);
});

test("an agent idle or done for longer than the timer falls asleep, longest idle first", () => {
  const all = [agent("t1"), agent("t2", { status: "done" }), agent("t3")];
  assert.deepEqual(due(all, { lastActive: [["t2", now - 90 * MIN], ["t3", now - 30 * MIN]] }), ["t2", "t1"]);
  // 5 min to 24 h: the timer is cswap's.
  assert.deepEqual(due(all, { policy: { ...policy, auto_sleep_minutes: 1440 } }), []);
  assert.deepEqual(due(all, { policy: { ...policy, auto_sleep_minutes: 5 } }), ["t1", "t2", "t3"]);
  // Never seen active yet counts from now.
  assert.deepEqual(dueToSleep({ all, policy, lastActive: new Map(), now }), []);
});

test("off puts no agent to sleep, however long it was idle", () => {
  const ages = [["t1", now - 30 * 86400000]];
  assert.deepEqual(due([agent("t1")], { policy: { ...policy, auto_sleep_minutes: 0 }, lastActive: ages }), []);
  assert.deepEqual(due([agent("t1")], { policy: null, lastActive: ages }), []);
});

test("working, blocked and unknown states stay awake", () => {
  for (const status of ["working", "blocked", "error", null]) assert.deepEqual(due([agent("t1", { status })]), [], String(status));
});

test("the agent on screen stays awake", () => {
  assert.deepEqual(due([agent("t1"), agent("t2")], { looked: new Set(["t1"]) }), ["t2"]);
});

test("a pinned agent stays awake while cswap keeps those awake", () => {
  const all = [agent("t1"), agent("t2")];
  const pins = { t1: now - 5 };
  assert.deepEqual(due(all, { pins }), ["t2"]);
  assert.deepEqual(due(all, { pins, policy: { ...policy, keep_pinned_awake: false } }), ["t1", "t2"]);
  // Nothing pinned yet: the store holds nothing.
  assert.deepEqual(due(all, { pins: undefined }), ["t1", "t2"]);
});

test("sleepers, sub-agents, parents of a busy one, shells, other machines and refused ones are left alone", () => {
  assert.deepEqual(due([agent("t1", { labels: { [ASLEEP]: "1" } })]), []);
  assert.deepEqual(due([agent("t1"), agent("t2", { parent: "t1" })]), ["t1"]);
  // A grandchild in a turn protects the top one through an ended parent.
  assert.deepEqual(due([agent("t1"), agent("t2", { parent: "t1", state: "finished" }), agent("t3", { parent: "t2", status: "working" })]), []);
  assert.deepEqual(due([agent("t1", { program: { agent: false } }), agent("vps/t2"), agent("t3", { state: "finished" })]), []);
  // cswap refused it and it did nothing since; then it did.
  const refused = new Map([["t1", now - 60 * MIN]]);
  assert.deepEqual(due([agent("t1")], { refused }), []);
  assert.deepEqual(due([agent("t1")], { refused, lastActive: [["t1", now - 40 * MIN]] }), ["t1"]);
});

test("the footer's restore and the dialog's read cswap's answer the same way", () => {
  assert.equal(restored.toString(), dialog.restored.toString());
  assert.equal(movedPins.toString(), dialog.movedPins.toString());
});

test("a restore counts who is back, asleep or awake, and who is not", () => {
  const rows = [
    { did: "run", asleep: true }, { did: "typed", started: true, asleep: false }, { did: "typed", started: false, asleep: true },
    { did: "failed" }, { did: "skipped", asleep: true },
  ];
  assert.deepEqual(restored(rows), { back: 2, asleep: 1, failed: 2 });
});

test("a pinned agent restored into a new terminal is pinned there", () => {
  const rows = [
    { terminal: "t1", did: "run", now: "t9", pinned: true },
    { terminal: "t2", did: "run", now: "t10", pinned: false },
    { terminal: "t3", did: "typed", started: true, now: "t3", pinned: true },
    { terminal: "t4", did: "run", now: "t11", pinned: true },
  ];
  // t4's pin went with its terminal: pinned as of now.
  assert.deepEqual(movedPins({ t1: 5, t3: 7 }, rows, now), { t1: 5, t3: 7, t9: 5, t11: now });
  assert.equal(movedPins({ t3: 7 }, rows.slice(1, 3), now), null);
});

test("the restore after a stop says who is back, and who cannot wake", () => {
  const asleep = { did: "run", asleep: true }, awake = { did: "run", asleep: false };
  const there = { did: "skipped", there: "asleep", can_wake: true };
  const stuck = { ...there, can_wake: false };
  const title = (...rows) => startupToast(rows)?.title;
  assert.equal(startupToast([there]), null);
  assert.equal(title(asleep, asleep), "2 agents back, asleep");
  assert.equal(title(awake), "1 agent back, awake");
  assert.equal(title(awake, asleep), "2 agents back, 1 awake and 1 asleep");
  assert.equal(title(asleep, { did: "skipped", there: null }), "1 agent did not come back");
  assert.deepEqual(startupToast([there, stuck]), { title: "1 sleeping agent cannot wake", body: "Open Restore in the sidebar to see why.", level: "warning" });
  assert.match(startupToast([asleep, stuck]).body, /^1 sleeping agent cannot wake\. Open Restore/);
});

test("a pin a restore carried keeps an agent awake before the agents list takes it over", () => {
  const all = [agent("t1", { labels: { "cswap.pin.moved": "1700" } }), agent("t2", { labels: { "cswap.pin.moved": "" } })];
  assert.deepEqual(due(all), ["t2"]);
  assert.deepEqual(due(all, { policy: { ...policy, keep_pinned_awake: false } }), ["t1", "t2"]);
});
