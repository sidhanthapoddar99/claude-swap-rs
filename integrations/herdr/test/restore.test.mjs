// The grouping the agents list and the Restore dialog share, and what the
// dialog says about each row.
import { test } from "node:test";
import assert from "node:assert/strict";
import { NO_SPACE, bySpace, dateGroup, duration, placeNames, savedSpace, sections } from "../mods/cswap-agents/groups.js";
import { RUNNING, VIEWS, canRestore, outcomeOf, readAnswer, restoreGroups, restoreToast, rowState, rowTitle, startupShown, tilde, viewOf, workingOn } from "../mods/cswap-agents/restore-rows.js";

// A Wednesday noon, local time.
const now = new Date(2026, 11, 16, 12, 0).getTime();
const at = (day, hour = 12, minute = 0) => new Date(2026, 11, day, hour, minute).getTime();
const secs = (ms) => Math.floor(ms / 1000);
const row = (terminal, extra = {}) => ({ terminal, agent: "claude", agent_name: "Claude Code", account: "work", did: "typed", there: null, why: null, ...extra });
const there = (terminal, word, extra = {}) => row(terminal, { did: "skipped", there: word, why: "it is there", ...extra });
const shape = (groups) => groups.map((g) => [g.label, g.members.map((e) => e.row.terminal)]);

test("a date falls in its calendar day's group", () => {
  const label = (ms) => dateGroup(ms, now).label;
  assert.equal(label(at(16, 0)), "Today");
  assert.equal(label(now + 60000), "Today");
  // Less than a day ago, but before midnight.
  assert.equal(label(at(15, 23, 59)), "Yesterday");
  assert.equal(label(at(15, 0)), "Yesterday");
  assert.equal(label(at(14, 23, 59)), "This week");
  assert.equal(label(at(10, 0)), "This week");
  assert.equal(label(at(9, 23, 59)), "Older");
  assert.equal(label(0), "Older");
});

test("sections cut sorted items where the group changes", () => {
  const got = sections([1, 1, 2, 3, 3], (n) => ({ id: `g${n}`, label: String(n) }));
  assert.deepEqual(got, [
    { id: "g1", label: "1", members: [1, 1] },
    { id: "g2", label: "2", members: [2] },
    { id: "g3", label: "3", members: [3, 3] },
  ]);
  assert.deepEqual(sections([], () => ({ id: "x" })), []);
});

test("bySpace keeps each space's order and what is in none", () => {
  const got = bySpace([["a", 1], ["b", 2], ["a", 3], [null, 4], [undefined, 5]], ([s]) => s);
  assert.deepEqual(got.of("a"), [["a", 1], ["a", 3]]);
  assert.deepEqual(got.of("gone"), []);
  assert.deepEqual(got.none.map(([, n]) => n), [4, 5]);
});

test("a saved agent's space is its id's, else the one its place names", () => {
  const sp = [{ id: "s1", name: "open-src" }, { id: "s2", name: "General" }];
  assert.equal(savedSpace(sp, ["s2"], "open-src / cswap").id, "s2");
  assert.equal(savedSpace(sp, [undefined, "s1"], null).id, "s1");
  // The id is gone (herdr made the space again), the name is not.
  assert.equal(savedSpace(sp, ["old"], "open-src / cswap").id, "s1");
  assert.equal(savedSpace(sp, [null], "elsewhere / x"), null);
  assert.equal(savedSpace(sp, [], null), null);
  assert.deepEqual(placeNames("open-src / a / b"), { space: "open-src", tab: "a / b" });
  assert.deepEqual(placeNames(null), { space: null, tab: null });
});

test("durations are short", () => {
  assert.deepEqual([30e3, 5 * 60e3, 3 * 3600e3, 50 * 3600e3].map(duration), ["<1m", "5m", "3h", "2d"]);
});

test("by date: newest group first, newest row first, the save's time for an unknown one", () => {
  const rows = [
    row("t1", { active_at: secs(at(1)) }),
    row("t2", { active_at: secs(at(16, 9)) }),
    row("t3", { active_at: secs(at(15, 9)) }),
    row("t4", { active_at: secs(at(16, 11)) }),
    row("t5", { active_at: null }),
  ];
  const groups = restoreGroups(rows, { view: "date", savedAt: secs(at(12)), now });
  assert.deepEqual(shape(groups), [["Today", ["t4", "t2"]], ["Yesterday", ["t3"]], ["This week", ["t5"]], ["Older", ["t1"]]]);
});

test("by space: the list's space order, No space last, empty spaces left out", () => {
  const sp = [{ id: "s2", name: "neurasutra" }, { id: "s1", name: "open-src" }, { id: "s3", name: "empty" }];
  const rows = [
    row("t1", { space: null, place: null, active_at: secs(at(16, 11)) }),
    row("t2", { space: "s1", active_at: secs(at(10)) }),
    row("t3", { space: null, place: "open-src / cswap", active_at: secs(at(15)) }),
    row("t4", { space: "s2", active_at: secs(at(2)) }),
  ];
  const groups = restoreGroups(rows, { view: "space", sp, now });
  assert.deepEqual(shape(groups), [["neurasutra", ["t4"]], ["open-src", ["t3", "t2"]], [NO_SPACE, ["t1"]]]);
});

test("what needs restoring is on top of its group, and running agents are last in one of their own", () => {
  const sp = [{ id: "s1", name: "open-src" }];
  const rows = [
    there("t1", "running", { space: "s1", active_at: secs(at(16, 11)) }),
    there("t2", "asleep", { space: "s1", active_at: secs(at(16, 10)) }),
    row("t3", { space: "s1", active_at: secs(at(16, 8)) }),
    row("t4", { space: "s1", did: "run", active_at: secs(at(16, 9)) }),
  ];
  for (const [view, label] of [["date", "Today"], ["space", "open-src"]]) {
    const groups = restoreGroups(rows, { view, sp, now });
    assert.deepEqual(shape(groups), [[label, ["t4", "t3", "t2"]], ["Running", ["t1"]]], view);
    assert.deepEqual(groups.map((g) => g.todo), [2, 0]);
    assert.equal(groups.at(-1).id, RUNNING);
  }
});

test("the view is the one chosen, else the agents list's", () => {
  assert.deepEqual(VIEWS.map((v) => v.label), ["By date", "By space"]);
  assert.equal(viewOf("date", "grouped"), "date");
  assert.equal(viewOf("space", "priority"), "space");
  assert.equal(viewOf(undefined, "grouped"), "space");
  assert.equal(viewOf(null, "priority"), "date");
  assert.equal(viewOf("nonsense", undefined), "date");
});

test("a row's state is cswap's word, with its reason when something stops it", () => {
  assert.equal(rowState(row("t1")).word, "to restore");
  assert.equal(rowState(there("t1", "running")).word, "running");
  assert.equal(rowState(there("t1", "asleep")).word, "asleep");
  assert.equal(rowState(there("t1", "asleep")).why, undefined);
  // Asleep there, but a click would not wake it: cswap's reason is on the row.
  const gone = "asleep in t5my, but cannot wake because its folder is gone: /tmp/x";
  assert.deepEqual(rowState(there("t1", "asleep", { can_wake: false, why: gone })), { kind: "skipped", word: "can't wake", why: gone });
  assert.equal(rowState(there("t1", "asleep", { can_wake: true })).word, "asleep");
  // It may hold an asleep label or run another agent: cswap's reason counts.
  const off = rowState(row("t1", { did: "skipped", asleep: true, why: "codex-2 is disabled" }));
  assert.deepEqual([off.kind, off.word, off.why], ["skipped", "can't restore", "codex-2 is disabled"]);
  assert.equal(rowState(row("t1", { why: "it did not start last time" })).why, "it did not start last time");
  assert.equal(rowState(row("t1", { did: "failed", why: "no" })).kind, "failed");
  // Asked back asleep, a pinned one says why it is not; cswap's own reason wins.
  const pinned = { pinned: true, asleep: false };
  assert.equal(rowState(row("t1", pinned), { asleep: true }).why, "It comes back awake, because it is pinned.");
  assert.equal(rowState(row("t1", { ...pinned, why: "it did not start last time" }), { asleep: true }).why, "it did not start last time");
  for (const [r, asked] of [[row("t1", pinned), false], [row("t1", { pinned: true, asleep: true }), true], [row("t1", { asleep: true }), true]]) {
    assert.equal(rowState(r, { asleep: asked }).why, null);
  }
  assert.equal(canRestore(row("t1", { did: "run" })), true);
  assert.equal(canRestore(there("t1", "asleep")), false);
});

test("a restore from the dialog shows what became of the row, in its place", () => {
  const running = there("t1", "running", { active_at: secs(now) });
  assert.equal(rowState(row("t1"), { busy: true }).word, "starting…");
  assert.equal(rowState(row("t1"), { was: { did: "failed", why: "hc said no" } }).why, "hc said no");
  assert.equal(rowState(running, { was: { did: "typed", started: false } }).word, "check it");
  assert.equal(rowState(running, { was: { did: "run", now: "t9", asleep: true } }).tip, "started again as t9, asleep");
  // Just restored, it does not vanish into the folded Running group.
  const stateOf = (r) => rowState(r, { was: { did: "typed", started: true } });
  assert.deepEqual(shape(restoreGroups([running], { view: "date", stateOf, now })), [["Today", ["t1"]]]);
  // A skip in an earlier run says nothing new: the plan counts.
  assert.equal(rowState(running, { was: { did: "skipped" } }).word, "running");
});

test("an outcome follows its agent to the new terminal, not another agent in the old one", () => {
  const done = [{ terminal: "t7", now: "t99", session: "A", did: "run" }, { terminal: "t8", session: "B", did: "failed" }];
  assert.equal(outcomeOf(done, row("t99", { session: "A" })), done[0]);
  assert.equal(outcomeOf(done, row("t7", { session: "C" })), undefined);
  assert.equal(outcomeOf(done, row("t8", { session: "B" })), done[1]);
  assert.equal(outcomeOf(done, row("t8", { session: null })), done[1]);
  assert.equal(outcomeOf(done, row("t9")), undefined);
});

test("cswap's reason is said when it failed before it had an answer", () => {
  assert.deepEqual(readAnswer({ stdout: '{"terminals":[]}' }).terminals, []);
  assert.throws(() => readAnswer({ stdout: "", stderr: "Error: herdr is not running\n" }), /^Error: herdr is not running$/);
  assert.throws(() => readAnswer({ stdout: " \n", stderr: "" }), /cswap did not answer/);
  assert.throws(() => readAnswer({ stdout: "{}", stderr: "" }), /cswap did not answer/);
});

test("the toast says what came back, what did not, and when nothing did", () => {
  const run = { did: "run" }, asleep = { did: "run", asleep: true }, blocked = { did: "skipped", there: null };
  const says = (...rows) => { const { title, body, level } = restoreToast(rows); return [title, body, level]; };
  assert.deepEqual(says(there("t1", "running")), ["Nothing to restore", "Every agent is there already.", "info"]);
  assert.deepEqual(says(blocked), ["Nothing restored", "1 agent can't be restored: the Restore list says why.", "warning"]);
  assert.deepEqual(says(run, run), ["2 agents restored", "Each is back in its conversation, idle.", "info"]);
  assert.match(says(asleep)[1], /^Each is back asleep\./);
  assert.match(says(asleep, run, blocked)[1], /^1 asleep, 1 running\..* 1 agent can't be restored/);
  assert.deepEqual([says(run, { did: "typed", started: false })[0], says({ did: "failed" })[2]], ["1 agent did not start", "error"]);
});

test("a restore is at work until it is done, dropped, or its app ended", () => {
  const yes = () => true, no = () => false;
  assert.equal(workingOn(null, yes, 5), null);
  assert.equal(workingOn({ id: 1, only: null, until: 10 }, no, 5), "all");
  assert.equal(workingOn({ id: 1, only: "t7", until: 10, taken: true }, yes, 5), "t7");
  assert.equal(workingOn({ id: 1, only: null, until: 10, taken: true }, no, 5), null);
  assert.equal(workingOn({ id: 1, only: null, until: 10 }, yes, 10), null);
  assert.equal(workingOn({ id: 1, only: null, done: [] }, yes, 5), null);
});

test("the failed restore after a stop shows while agents are left to restore", () => {
  const failed = { message: "core reconnecting", at: 1 };
  assert.equal(startupShown(failed, { previous: false, todo: 2 }), true);
  assert.equal(startupShown(failed, { previous: false, todo: 0 }), false);
  assert.equal(startupShown(failed, { previous: true, todo: 2 }), false);
  assert.equal(startupShown(null, { previous: false, todo: 2 }), false);
});

test("a title is the chat's, else the name, the tab, the agent", () => {
  assert.equal(rowTitle(row("t1", { title: "Fix the lag", name: "net", place: "a / b" })), "Fix the lag");
  assert.equal(rowTitle(row("t1", { title: "Claude Code", name: "net" })), "net");
  assert.equal(rowTitle(row("t1", { title: null, place: "open-src / longhaul" })), "longhaul");
  assert.equal(rowTitle(row("t1", { place: "open-src / 4" })), "Claude Code");
});

test("the home folder is ~", () => {
  assert.equal(tilde("/home/sid/code", "/home/sid"), "~/code");
  assert.equal(tilde("/home/sid", "/home/sid"), "~");
  assert.equal(tilde("/home/sidney/code", "/home/sid"), "/home/sidney/code");
  assert.equal(tilde(null, "/home/sid"), null);
});
