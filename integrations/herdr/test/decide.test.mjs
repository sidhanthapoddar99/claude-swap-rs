// The agents list's row decisions, without a window:
//   node --test integrations/herdr/test/*.test.mjs
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import {
  ASLEEP, AGENT, NAME, HERDR_PIN, PINNED, PIN_MOVED, UNKNOWN_AGENT, SPACE_GAP, HEAD_GAP, carriedPins,
  machineOf, sleepState, agentKind, heldProgram, tellingTitle, tabName, savedName, sleeperName, sleeperTitle,
  inheritedPins, prunedPins, togglePin, splitPinned, labelChores, gapAbove, machineFoldKey,
  hiddenSet, shownWorld, renamedKeys, renamedAddresses, renamedFolds, machineRows, needsColor, statusColor,
  pendingKept, PENDING_NAME_MS, spaceByWhere, isSleeperArgv, remoteWakeRefusal, withErrors, renameRefusal,
  nextId, newRun, busyStart, busyEnd, busyNext, busyOverdue, BUSY_FORGET_MS, lateVerdict, firstWorking, CswapRunner, SWITCH_MS, BUSY_MARGIN_MS,
  stays, selectionSwitch,
  UTILITY, UTILITY_NAMES, kindOf, plainRows, endAsks, endsWith, endText, spaceCounts, terminalItems,
  RESTORE, RESTORE_CHOICES, restoreChoice, restoreLabel, closedPlainTip, reopenName, keepFor, keepsHidden, unkeepShown, UNKEEP_TRIES, UNKEEP_GAP_MS,
} from "../mods/cswap-agents/decide.js";
import * as paneKind from "../mods/cswap-pane/kind.js";
import { DASHBOARDS } from "../mods/cswap-chrome/dashboards.js";

const now = 1_800_000_000_000;
const sleeper = (address, extra = {}) => ({ address, state: "live", status: null, program: { key: "program", name: "cswap", agent: false }, labels: { [ASLEEP]: String(now / 1000 - 3600) }, ...extra });

test("machineOf splits a machine's address", () => {
  assert.equal(machineOf("devbox/t7z"), "devbox");
  assert.equal(machineOf("t7z"), null);
  assert.equal(machineOf(undefined), null);
});

test("a remote sleeper is asleep by its label alone", () => {
  assert.equal(sleepState(sleeper("devbox/t1g"), { now }).asleep, true);
  // cswap's look here says nothing about another computer's terminals.
  assert.equal(sleepState(sleeper("devbox/t1g"), { ls: new Map(), lsAt: now, now }).asleep, true);
});

test("a remote agent that runs is awake whatever its label says", () => {
  // devbox/t7z: woken, still carrying a label from before.
  const running = sleeper("devbox/t7z", { status: "working", program: { key: "claude", name: "Claude Code", agent: true } });
  assert.equal(sleepState(running, { now }).asleep, false);
  // The status may only reach agents(), not terminals().
  const listedOnly = sleeper("devbox/t7z", { program: { key: "program", agent: false } });
  assert.equal(sleepState(listedOnly, { listed: new Map([["devbox/t7z", "idle"]]), now }).asleep, false);
  // Or only its program says so.
  const programOnly = sleeper("devbox/t7z", { program: { key: "claude", name: "Claude Code", agent: true } });
  assert.equal(sleepState(programOnly, { now }).asleep, false);
});

test("a local label cswap did not see is left over", () => {
  const k = sleeper("t1g");
  assert.equal(sleepState(k, { ls: new Map(), lsAt: now, now }).asleep, false);
  assert.equal(sleepState(k, { ls: new Map([["t1g", { asleep: true }]]), lsAt: now, now }).asleep, true);
  // Before cswap's first look, the label counts.
  assert.equal(sleepState(k, { now }).asleep, true);
  // A label newer than cswap's look counts too.
  const fresh = sleeper("t1g", { labels: { [ASLEEP]: String(now / 1000) } });
  assert.equal(sleepState(fresh, { ls: new Map(), lsAt: now, now }).asleep, true);
});

test("a wake keeps the row until the agent reports", () => {
  const woken = { address: "t1g", state: "live", status: null, program: { key: "claude", agent: true }, labels: {} };
  assert.equal(sleepState(woken, { wokeAt: now - 1000, now }).asleep, true);
  assert.equal(sleepState({ ...woken, status: "idle" }, { wokeAt: now - 1000, now }).asleep, false);
  assert.equal(sleepState(woken, { wokeAt: now - 30000, now }).expired, true);
});

test("a sleeper's agent travels in its label, with a plain icon when unknown", () => {
  assert.equal(agentKind({ labels: { [AGENT]: "codex" } }, "claude"), "codex");
  assert.equal(agentKind({ labels: {} }, "claude"), "claude");
  assert.equal(agentKind({ labels: {} }), null);
  assert.equal(heldProgram("agy").icon, "icons/antigravity.svg");
  assert.equal(heldProgram(null), UNKNOWN_AGENT);
  assert.equal(heldProgram("nonsense").icon, "icons/agent.svg");
  const live = { icon: "icons/claude.svg", name: "Claude Code", tint: false };
  assert.equal(heldProgram("claude", new Map([["icons/claude.svg", live]])), live);
});

test("a sleeper's own command line is not a name", () => {
  assert.equal(tellingTitle("cswap herdr sleeper ", { name: "cswap", key: "program" }), null);
  assert.equal(tellingTitle("Cswap TUI dashboard rewrite", { name: "Claude Code", key: "claude" }), "Cswap TUI dashboard rewrite");
  assert.equal(tellingTitle("sid@devbox: ~", null), null);
  assert.equal(tellingTitle("claude", { name: "Claude Code", key: "claude" }), null);
});

test("a tab named like cswap still names the agent asleep in it", () => {
  const tab = { named: true, name: "cswap" };
  // The sleeper's program is cswap; only the held agent's name is set aside.
  assert.equal(tabName(tab, true, ["Claude Code", "claude"]), "cswap");
  assert.equal(tabName({ named: true, name: "Claude Code" }, true, ["Claude Code"]), null);
  assert.equal(tabName(tab, false, []), null);
  assert.equal(tabName({ named: false, name: "2" }, true, []), null);
});

test("names: one given here, then this computer's record, then the owner's label", () => {
  const k = { labels: { [NAME]: "from-label" } };
  // A viewer's own name for another computer's terminal beats its owner's label.
  assert.equal(savedName("devbox/t5", k, { "devbox/t5": "mine" }), "mine");
  assert.equal(savedName("t5", k, {}), "from-label");
  assert.equal(savedName("t5", { labels: { [NAME]: "  " } }, { t5: "mine" }), "mine");
  assert.equal(savedName("t5", k, {}, new Map([["t5", "just-now"]])), "just-now");
  assert.equal(savedName("t5", k, {}, new Map([["t5", ""]])), null);
  assert.equal(savedName("t5", null, null), null);
});

test("a sleeper shows its address only when nothing names it", () => {
  assert.equal(sleeperName({ address: "devbox/t7z", tab: "cswap" }), "cswap");
  assert.equal(sleeperName({ address: "devbox/t7z", saved: "lead" }), "lead");
  assert.equal(sleeperName({ address: "devbox/t7z", terminal: " review " }), "review");
  assert.equal(sleeperName({ address: "devbox/t7z", held: "Claude Code" }), "Claude Code");
  assert.equal(sleeperName({ address: "devbox/t7z" }), "devbox/t7z");
});

test("a sleeper keeps the title it showed awake", () => {
  const claude = { key: "claude", name: "Claude Code" };
  // cswap's sleeper puts the conversation's title on its terminal.
  const titled = sleeper("t5qq", { title: "Internet lagging and slow" });
  assert.equal(sleeperTitle(titled, claude), "Internet lagging and slow");
  // One an older cswap started still shows its command line; cswap herdr ls
  // read the title from the conversation.
  const old = sleeper("t315", { title: "cswap herdr sleeper " });
  assert.equal(sleeperTitle(old, claude), null);
  assert.equal(sleeperTitle(old, claude, "Computer not waking from sleep"), "Computer not waking from sleep");
  // The terminal's own title wins over the local read; neither names the agent's kind.
  assert.equal(sleeperTitle(titled, claude, "Older"), "Internet lagging and slow");
  assert.equal(sleeperTitle(sleeper("t1", { title: "Claude Code" }), claude, "claude"), null);
  // The row: a tab named after the agent names nothing, so the title shows,
  // as it does on the awake row in the same tab.
  const tab = tabName({ named: true, name: "Claude Code" }, true, ["Claude Code", "claude"]);
  assert.equal(sleeperName({ address: "t5qq", tab, title: sleeperTitle(titled, claude), held: "Claude Code" }), "Internet lagging and slow");
  assert.equal(sleeperName({ address: "t315", tab, title: sleeperTitle(old, claude), held: "Claude Code" }), "Claude Code");
  // A name someone gave still comes first.
  assert.equal(sleeperName({ address: "t5f9", terminal: "field-designs", title: "Some chat", held: "Claude Code" }), "field-designs");
  assert.equal(sleeperName({ address: "t5f9", saved: "lead", title: "Some chat" }), "lead");
});

test("old label pins are taken over only for this computer's terminals", () => {
  const all = [
    { address: "t1", state: "live", labels: { [HERDR_PIN]: "1" } },
    { address: "t2", state: "live", labels: {} },
    { address: "devbox/t3", state: "live", labels: { [HERDR_PIN]: "1" } },
  ];
  assert.deepEqual(inheritedPins(all, ["devbox/t9"]).sort(), ["devbox/t9", "t1"]);
  // Nothing of this computer listed yet: wait.
  assert.equal(inheritedPins([all[2]]), null);
  assert.equal(inheritedPins([]), null);
});

test("a pin ends with its terminal, and waits while its computer is out of reach", () => {
  const pins = { t1: 1, t2: 2, "devbox/t3": 3, "vps/t4": 4 };
  const all = [
    { address: "t1", state: "live" },
    { address: "t2", state: "finished" },
    { address: "devbox/t5", state: "live" },
  ];
  // t2 ended; devbox lists terminals but not t3; vps lists none (unreachable).
  assert.deepEqual(prunedPins(pins, all), { t1: 1, "vps/t4": 4 });
  assert.equal(prunedPins({ t1: 1 }, all), null);
  // A start with nothing listed drops nothing.
  assert.equal(prunedPins(pins, []), null);
});

test("local and remote pins survive sleep, the shell in between, and an external wake", () => {
  const pins = { t1: 1, "devbox/t1": 2 };
  const sleeping = Object.keys(pins).map((address) => sleeper(address));
  const awake = sleeping.map((k) => ({ ...k, status: "idle", labels: {}, program: { key: "codex", agent: true } }));
  const shells = sleeping.map((k) => ({ ...k, labels: {}, program: { key: "bash", agent: false } }));
  const other = sleeper("t2");

  for (const state of [awake, shells, sleeping, awake]) {
    assert.equal(prunedPins(pins, [...state, other]), null);
  }

  const entries = [...sleeping, other].map((k) => ({ k }));
  assert.deepEqual(splitPinned(entries, pins, (e) => e.k.address), [entries.slice(0, 2), entries.slice(2)]);
  // A wake simply puts the agent back at the same address, with no pin to move.
  assert.deepEqual(splitPinned(awake, pins), [awake, []]);
});

test("unpinning a sleeper removes only its pin, and keeps it off when it wakes", () => {
  const k = sleeper("devbox/t1");
  const pins = { t1: 1, "devbox/t1": 2 };
  const next = togglePin(pins, k.address, now);
  assert.deepEqual(next, { t1: 1 });
  assert.deepEqual(pins, { t1: 1, "devbox/t1": 2 });
  assert.deepEqual(splitPinned([k], next), [[], [k]]);
  const awake = { address: k.address, state: "live", status: "idle" };
  assert.deepEqual(splitPinned([awake], next), [[], [awake]]);
  assert.deepEqual(togglePin(next, k.address, now), { t1: 1, "devbox/t1": now });
});

test("a renamed computer keeps its sleeping agent's pin", () => {
  const pins = renamedAddresses({ "devbox/t1": 1, t1: 2 }, "devbox", "desk");
  const k = sleeper("desk/t1");
  assert.deepEqual(pins, { "desk/t1": 1, t1: 2 });
  assert.equal(prunedPins(pins, [k]), null);
  assert.deepEqual(splitPinned([k], pins), [[k], []]);
});

test("this computer fixes its own terminals' labels, never another's", () => {
  const nowS = now / 1000;
  const all = [
    // A woken agent still labelled asleep for an hour.
    { address: "t7z", state: "live", status: "working", labels: { [ASLEEP]: String(nowS - 3600) } },
    // A sleeper cswap saw, from before the kind label.
    { address: "t1g", state: "live", status: null, labels: { [ASLEEP]: String(nowS - 600) } },
    // A label set a moment ago while the old status still shows: left alone.
    { address: "t2", state: "live", status: "idle", labels: { [ASLEEP]: String(nowS - 5) } },
    { address: "devbox/t9", state: "live", status: "idle", labels: { [ASLEEP]: String(nowS - 3600) } },
    { address: "t4", state: "live", labels: { [NAME]: "kept" } },
    { address: "t5", state: "live", labels: {} },
  ];
  const ls = new Map([["t1g", { agent: "claude", asleep: true }]]);
  const names = { t4: "other", t5: "named-here", "devbox/t9": "x" };
  const chores = labelChores(all, { ls, names, nowS });
  assert.deepEqual(chores.map(({ address, labels }) => ({ address, labels })), [
    { address: "t7z", labels: [`${ASLEEP}=`] },
    { address: "t1g", labels: [`${AGENT}=claude`] },
    { address: "t5", labels: [`${NAME}=named-here`] },
  ]);
  // Without names, names are not written.
  assert.equal(labelChores(all, { ls, nowS }).some((c) => c.address === "t5"), false);
  // A later stale label (it slept and its sleeper died again) is a new chore.
  const again = labelChores([{ ...all[0], labels: { [ASLEEP]: String(nowS - 120) } }], { nowS });
  assert.notEqual(again[0].key, chores[0].key);
  // cswap sees a sleeper there: the label is not stale, whatever herdr heard.
  assert.deepEqual(labelChores([all[0]], { ls: new Map([["t7z", { agent: "claude", asleep: true }]]), nowS })
    .map((c) => c.labels), [[`${AGENT}=claude`]]);
});

test("each pin is written on its own terminal for cswap, and taken off with the pin", () => {
  const k = (address, pinned) => ({ address, state: "live", status: "idle", labels: pinned ? { [PINNED]: pinned } : {} });
  const all = [k("t1"), k("t2", "7"), k("t3", "9"), k("t4"), k("devbox/t5")];
  const pins = { t1: 5, t3: 9, "devbox/t5": 6 };
  const labels = (chores) => chores.map(({ address, labels }) => ({ address, labels }));
  assert.deepEqual(labels(labelChores(all, { pins })), [
    { address: "t1", labels: [`${PINNED}=5`] },
    { address: "t2", labels: [`${PINNED}=`] },
  ]);
  // Pinned, unpinned and pinned again: each is a chore of its own.
  const key = (pinned, pins) => labelChores([k("t1", pinned)], { pins })[0].key;
  const keys = [key(null, { t1: 5 }), key("5", {}), key(null, { t1: 8 }), key("8", {})];
  assert.equal(new Set(keys).size, 4);
  // Until this computer's pins are known, none is touched.
  assert.deepEqual(labelChores(all), []);
});

test("a name given here waits for its label only a while", () => {
  const k = { state: "live", labels: { [NAME]: "old" } };
  assert.equal(pendingKept("new", now, k, now + 1000), true);
  assert.equal(pendingKept("new", now, k, now + PENDING_NAME_MS), false);
  assert.equal(pendingKept("new", now, { ...k, labels: { [NAME]: " new " } }, now + 1000), false);
  assert.equal(pendingKept("new", now, { ...k, state: "finished" }, now + 1000), false);
});

test("a terminal belongs only to a space on its own machine", () => {
  const sp = [{ id: "s1", name: "~", machine: null }, { id: "devbox/s1", name: "~", machine: "devbox" }, { id: "s2", name: "cswap", machine: null }];
  assert.equal(spaceByWhere(sp, { address: "t1", labels: { where: "~ / 1" } }).id, "s1");
  assert.equal(spaceByWhere(sp, { address: "devbox/t1", labels: { where: "~ / 1" } }).id, "devbox/s1");
  // devbox has no "cswap" space shown (hidden, or gone): never this computer's.
  assert.equal(spaceByWhere(sp, { address: "devbox/t2", labels: { where: "cswap / 2" } }), null);
  assert.equal(spaceByWhere(sp, { address: "t3", labels: {} }), null);
});

test("a wake key goes to another computer's terminal only when cswap's sleeper is in front", () => {
  const sleeperArgv = ["/home/sid/.local/bin/cswap", "herdr", "sleeper", "eyJh"];
  assert.equal(isSleeperArgv(sleeperArgv), true);
  assert.equal(isSleeperArgv(["C:\\bin\\cswap.exe", "herdr", "sleeper", "x"]), true);
  assert.equal(isSleeperArgv(["cswap", "herdr", "ls", "x"]), false);
  assert.equal(isSleeperArgv(["cswap", "herdr", "sleeper"]), false);
  assert.equal(isSleeperArgv(null), false);
  const t = { state: "live", labels: { [ASLEEP]: "1" }, foreground: { name: "cswap", argv: sleeperArgv } };
  assert.equal(remoteWakeRefusal(t), null);
  // The sleeper exited and left its label: a shell is in front.
  assert.match(remoteWakeRefusal({ ...t, foreground: { name: "zsh", argv: ["-zsh"] } }), /zsh runs in it/);
  assert.match(remoteWakeRefusal({ ...t, labels: {} }), /not marked asleep/);
  assert.match(remoteWakeRefusal({ ...t, state: "finished" }), /not running/);
  assert.match(remoteWakeRefusal(null), /not running/);
});

test("an agent's error is its own state, not needs-you", () => {
  const ags = [{ address: "t1", status: "blocked" }, { address: "t2", status: "blocked" }];
  const all = [{ address: "t1", status: "error" }, { address: "t2", status: "blocked" }];
  assert.deepEqual(withErrors(ags, all).map((a) => a.status), ["error", "blocked"]);
  assert.equal(withErrors(ags, [{ address: "t2", status: "blocked" }]), ags);
});

test("spacing: folded headers stack, open groups and machines get room", () => {
  // All folded, first under nothing.
  assert.equal(gapAbove(null, "folded"), 0);
  assert.equal(gapAbove("folded", "folded"), 0);
  // An open group ends with a section gap before whatever follows.
  assert.equal(gapAbove("open", "folded"), SPACE_GAP);
  assert.equal(gapAbove("open", "open"), SPACE_GAP);
  // An open group right after a folded one stacks under it.
  assert.equal(gapAbove("folded", "open"), 0);
  // A machine heading: the same gap above whatever came before, a small one under it.
  assert.equal(gapAbove("open", "machine"), SPACE_GAP);
  assert.equal(gapAbove("folded", "machine"), SPACE_GAP);
  assert.equal(gapAbove("machine", "machine"), SPACE_GAP);
  assert.equal(gapAbove(null, "machine"), 0);
  assert.equal(gapAbove("machine", "open"), HEAD_GAP);
  assert.equal(gapAbove("machine", "folded"), HEAD_GAP);
});

test("a machine's fold is kept by its name", () => {
  assert.equal(machineFoldKey(null), "machine:");
  assert.equal(machineFoldKey("devbox"), "machine:devbox");
});

test("a hidden machine leaves the list, but the shown space stays with its agents", () => {
  const sp = [
    { id: "s1", machine: null, active: false, tabs: [{ id: "tb1" }] },
    { id: "devbox/s2", machine: "devbox", active: true, tabs: [{ id: "devbox/tb2" }] },
    { id: "devbox/s3", machine: "devbox", active: false, tabs: [{ id: "devbox/tb3" }] },
  ];
  const ps = [
    { pane: "p1", tab: "tb1", terminal: "t1" },
    { pane: "devbox/p2", tab: "devbox/tb2", terminal: "devbox/t2" },
    { pane: "devbox/p3", tab: "devbox/tb3", terminal: "devbox/t3" },
  ];
  const all = [{ address: "t1" }, { address: "devbox/t2" }, { address: "devbox/t3" }, { address: "devbox/t4", parent: "devbox/t2" }, { address: "devbox/t5", parent: "devbox/t4" }, { address: "devbox/t6" }];
  const ags = all.map((k) => ({ address: k.address }));
  const data = { ags, all, ps, sp };
  assert.equal(shownWorld(data, new Set()), data);
  const w = shownWorld(data, hiddenSet({ devbox: true, gone: false }));
  assert.deepEqual(w.sp.map((s) => s.id), ["s1", "devbox/s2"]);
  assert.deepEqual(w.ps.map((p) => p.pane), ["p1", "devbox/p2"]);
  assert.deepEqual(w.all.map((k) => k.address), ["t1", "devbox/t2", "devbox/t4", "devbox/t5"]);
  assert.deepEqual(w.ags.map((a) => a.address), ["t1", "devbox/t2", "devbox/t4", "devbox/t5"]);
  // Focus moves away: the machine is gone from the list.
  const away = shownWorld({ ...data, sp: sp.map((s) => ({ ...s, active: s.id === "s1" })) }, hiddenSet({ devbox: true }));
  assert.deepEqual(away.all.map((k) => k.address), ["t1"]);
});

test("a machine's rename carries what this computer keeps for it", () => {
  assert.deepEqual(renamedKeys({ devbox: true, vps: true }, "devbox", "desk"), { vps: true, desk: true });
  assert.equal(renamedKeys({ vps: true }, "devbox", "desk"), null);
  assert.deepEqual(renamedAddresses({ "devbox/t7": 1, t2: 2, "devbox2/t1": 3 }, "devbox", "desk"), { "desk/t7": 1, t2: 2, "devbox2/t1": 3 });
  assert.equal(renamedAddresses({ t2: 2 }, "devbox", "desk"), null);
  assert.deepEqual(
    renamedFolds(["machine:devbox", "sp-devbox/sp1", "sp-devbox2/sp1", "sp-s3", "pinned", "elsewhere-devbox", "devbox/t7", "devbox2/t7", "t7"], "devbox", "desk"),
    ["machine:desk", "sp-desk/sp1", "sp-devbox2/sp1", "sp-s3", "pinned", "elsewhere-desk", "desk/t7", "devbox2/t7", "t7"]);
  assert.equal(renamedFolds(["pinned"], "devbox", "desk"), null);
});

test("the Machines panel lists hc's machines and the off ones from cswap's records", () => {
  const rows = machineRows({
    machines: [
      { name: "vps", state: "needs_login", target: "vps", can_off: true, off_why: null },
      { name: "box", state: "connected", target: "box", can_off: false, off_why: "hc lists `x` for it, which cswap can't bring back" },
    ],
    off: [{ name: "devbox", target: "sid@devbox" }, { name: "vps", target: "vps" }],
  }, hiddenSet({ box: true }));
  // vps is both kept by hc and off in cswap's records: both rows show, neither switches.
  assert.deepEqual(rows.map((r) => [r.key, r.state, r.off, r.canSwitch, r.hidden, r.needsLogin]), [
    ["box", "connected", false, false, true, false],
    ["off:devbox", "off", true, true, false, false],
    ["vps", "needs login", false, false, false, true],
    ["off:vps", "off", true, false, false, false],
  ]);
  assert.match(rows[0].why, /`x`/);
  assert.match(rows[2].why, /an off machine is also called vps/);
  assert.match(rows[3].why, /a machine called vps is on here/);
  // An `on` at work.
  assert.equal(machineRows({ off: [{ name: "pi", claim: { pid: 1, at: 1 } }] })[0].state, "turning on");
  assert.deepEqual(machineRows(), []);
});

test("a rename never takes a name a machine or an off record has", () => {
  const data = { machines: [{ name: "box" }, { name: "vps" }], off: [{ name: "devbox" }] };
  assert.equal(renameRefusal("desk", "box", data), null);
  assert.equal(renameRefusal("box", "box", data), "same name");
  assert.equal(renameRefusal("", "box", data), "same name");
  assert.match(renameRefusal("vps", "box", data), /called vps already/);
  assert.match(renameRefusal("devbox", "box", data), /off machine is called devbox/);
});

test("needing input is yellow, an error red, from the theme's own colours", () => {
  const graphite = { blocked: "#f0705f", working: "#e5c07b", done: "#76a8ff", idle: "#696a6d", dim: "#555", ansi3: "#d8be87" };
  assert.equal(statusColor(graphite, "blocked"), "#d8be87");
  assert.equal(statusColor(graphite, "error"), "#f0705f");
  assert.equal(statusColor(graphite, "done"), "#76a8ff");
  assert.equal(statusColor(graphite, "nothing"), "#555");
  // A theme's own warning wins; with no yellow at all, working's colour.
  assert.equal(needsColor({ ...graphite, warning: "#ffaa00" }), "#ffaa00");
  assert.equal(needsColor({ working: "#e5c07b" }), "#e5c07b");
});

test("a switch row settles when its run ends, and at its deadline when no answer comes", () => {
  const t0 = 1_000_000;
  const ms = SWITCH_MS + BUSY_MARGIN_MS;
  const run = newRun(t0);
  let rows = busyStart({}, "t5fy", "switching…", ms, t0, run, { kind: "switch", key: "claude-2", name: "work" });
  assert.equal(rows.t5fy.word, "switching…");
  assert.equal(busyNext(rows), t0 + ms);
  // The answer that never comes: nothing is overdue before the deadline...
  assert.deepEqual(busyOverdue(rows, t0 + ms - 1), { rows, late: [], changed: false });
  // ...and at it the row comes off, with what the toast needs.
  const due = busyOverdue(rows, t0 + ms);
  assert.equal(due.changed, true);
  assert.deepEqual(due.rows, {});
  assert.deepEqual(due.late.map((r) => [r.address, r.at, r.what.kind]), [["t5fy", t0, "switch"]]);
  assert.equal(busyNext(due.rows), null);
  // The lost answer, if it ever arrives, ends nothing.
  assert.equal(busyEnd(due.rows, "t5fy", run), null);
  // Ended in time: the row goes.
  assert.deepEqual(busyEnd(rows, "t5fy", run), {});
});

test("a late answer never clears a newer run's row", () => {
  const first = newRun(0);
  let rows = busyStart({}, "t5", "switching…", 1000, 0, first);
  rows = busyOverdue(rows, 1000).rows;
  const second = newRun(2000);
  assert.notEqual(first, second);
  rows = busyStart(rows, "t5", "restarting…", 1000, 2000, second);
  assert.equal(busyEnd(rows, "t5", first), null);
  assert.equal(rows.t5.word, "restarting…");
  assert.deepEqual(busyEnd(rows, "t5", second), {});
  // Other rows stay.
  rows = busyStart(rows, "t6", "falling asleep…", 1000, 2000, "x");
  assert.deepEqual(Object.keys(busyEnd(rows, "t5", second)), ["t6"]);
});

test("rows from long ago, or malformed, go without a toast", () => {
  const rows = { t1: { word: "switching…", run: "a", at: 0, until: 1000 }, t2: { word: "x" }, t3: { word: "y", run: "c", at: 0, until: 10_000_000 } };
  const due = busyOverdue(rows, 1000 + BUSY_FORGET_MS + 1);
  assert.equal(due.changed, true);
  assert.deepEqual(due.late, []);
  assert.deepEqual(Object.keys(due.rows), ["t3"]);
  assert.equal(busyNext(rows), 1000);
  assert.equal(busyNext(null), null);
});

test("the toast for a lost answer says where the agent runs now", () => {
  const row = { address: "t5fy", at: 0, what: { kind: "switch", key: "claude-2", name: "work" } };
  const now = 135000;
  const moved = lateVerdict(row, { account: "claude-2", name: "work", status: "idle" }, now);
  assert.deepEqual([moved.level, moved.title], ["success", "t5fy runs on work now"]);
  // There, but waiting on a question: not a success.
  const asks = lateVerdict(row, { account: "claude-2", name: "work", status: "blocked" }, now);
  assert.equal(asks.level, "warning");
  assert.match(asks.body, /which account keeps the conversation/);
  // Elsewhere: where it runs now, not "still".
  const other = lateVerdict(row, { account: "claude-1", name: "side" }, now);
  assert.equal(other.title, "t5fy is not on work");
  assert.match(other.body, /after 135 s\. t5fy runs on side now\./);
  assert.doesNotMatch(other.body, /still/);
  // cswap could not be asked either.
  assert.deepEqual(lateVerdict(row, null, now), { title: "t5fy: moved?", body: "No answer from cswap after 135 s. Look at the terminal.", level: "warning" });
  assert.equal(lateVerdict({ address: "t2", at: 0, what: { kind: "restart" } }, null, 5000).title, "t2: restarted?");
  assert.equal(lateVerdict({ address: "t3", at: 0, what: { kind: "sleep" } }, null, 5000).title, "t3: asleep?");
});

test("the first that works is taken, in order, and a failure says why", async () => {
  const asked = [];
  const works = async (bin) => {
    asked.push(bin);
    if (bin === "cswap") throw new Error("not on PATH");
    return bin === "/home/me/.local/bin/cswap";
  };
  assert.equal(await firstWorking(["cswap", "/home/me/.local/bin/cswap", "/home/me/.cargo/bin/cswap"], works), "/home/me/.local/bin/cswap");
  assert.deepEqual(asked, ["cswap", "/home/me/.local/bin/cswap"]);
  await assert.rejects(firstWorking(["cswap"], works), /not on PATH/);
  await assert.rejects(firstWorking(["x"], async () => false), /none of them worked/);
});

// A fake exec: `there` holds the programs that exist; `answer(bin, args)` is
// what a command gives (a value, a promise, or a throw).
function fakeExec(there, answer) {
  const calls = [];
  const exec = async (bin, args) => {
    calls.push([bin, ...args].join(" "));
    if (!there.has(bin)) throw new Error(`${bin}: not found`);
    if (args[0] === "--version") return { code: 0, stdout: "cswap 1.12.2", stderr: "" };
    return answer(bin, args);
  };
  return { exec, calls };
}
const BINS = () => ["cswap", "/h/.local/bin/cswap", "/h/.cargo/bin/cswap"];

test("cswap's path is kept only once found: a lookup that never ends blocks nothing", async () => {
  const there = new Set(["/h/.local/bin/cswap"]);
  let hang = true;
  const calls = [];
  const exec = (bin, args) => {
    calls.push([bin, ...args].join(" "));
    // The first lookup belongs to a closing popup: it never settles.
    if (hang && args[0] === "--version") { hang = false; return new Promise(() => {}); }
    if (!there.has(bin)) return Promise.reject(new Error("not found"));
    return Promise.resolve(args[0] === "--version" ? { code: 0, stdout: "", stderr: "" } : { code: 0, stdout: "ok", stderr: "" });
  };
  const runner = new CswapRunner(BINS, exec);
  runner.path();
  assert.equal(runner.known(), false);
  // Another copy's command still finds cswap and runs.
  assert.equal((await runner.run(["herdr", "ls"], 1000)).stdout, "ok");
  assert.equal(runner.bin, "/h/.local/bin/cswap");
  assert.equal(typeof runner.bin, "string");
});

test("a command that fails or times out is never run again", async () => {
  const there = new Set(["cswap", "/h/.local/bin/cswap"]);
  const { exec, calls } = fakeExec(there, () => { throw new Error("timed out after 120000 ms"); });
  const runner = new CswapRunner(BINS, exec);
  await assert.rejects(runner.run(["herdr", "switch", "t5", "work"], 120000), /timed out/);
  assert.deepEqual(calls.filter((c) => c.includes("switch")), ["cswap herdr switch t5 work"]);
  assert.equal(runner.bin, "cswap");
});

test("a cswap that went away is found again, and the command runs once from there", async () => {
  const there = new Set(["/h/.cargo/bin/cswap"]);
  const { exec, calls } = fakeExec(there, (bin) => ({ code: 0, stdout: bin, stderr: "" }));
  const runner = new CswapRunner(BINS, exec);
  assert.equal((await runner.run(["herdr", "ls"])).stdout, "/h/.cargo/bin/cswap");
  // It moves: removed from cargo's folder, installed in ~/.local/bin.
  there.delete("/h/.cargo/bin/cswap");
  there.add("/h/.local/bin/cswap");
  calls.length = 0;
  assert.equal((await runner.run(["herdr", "ls"])).stdout, "/h/.local/bin/cswap");
  assert.deepEqual(calls.filter((c) => c.endsWith("herdr ls")), ["/h/.cargo/bin/cswap herdr ls", "/h/.local/bin/cswap herdr ls"]);
  assert.equal(runner.bin, "/h/.local/bin/cswap");
  // Gone everywhere: says so.
  there.clear();
  await assert.rejects(runner.run(["herdr", "ls"]), /not found/);
});

test("every program the runner starts goes through the caller's start", async () => {
  const there = new Set(["/h/.local/bin/cswap"]);
  const { exec, calls } = fakeExec(there, () => ({ code: 0, stdout: "ok", stderr: "" }));
  const runner = new CswapRunner(BINS, exec);
  const started = [];
  // The list's start: the program begins inside a call it owns.
  const start = (f) => { started.push(calls.length); const p = f(); started.push(calls.length); return p; };
  assert.equal((await runner.run(["herdr", "switch", "t2", "work", "--force"], 1000, start)).stdout, "ok");
  // Two lookups (the first not found), then the command: each started inside start.
  assert.deepEqual(calls, ["cswap --version", "/h/.local/bin/cswap --version", "/h/.local/bin/cswap herdr switch t2 work --force"]);
  assert.deepEqual(started, [0, 1, 1, 2, 2, 3]);
  // Without one, it starts at once, as before.
  assert.equal((await runner.run(["herdr", "ls"], 1000)).stdout, "ok");
});

test("a selection moves only the agents that can, and says why when none does", () => {
  const info = (terminal, account, extra = {}) => ({ terminal, account, conversation: "open", children_working: [], ...extra });
  const infos = [
    info("t1", "claude-1"),
    info("t2", "claude-2"),
    info("t3", "claude-1", { why_not: "t3 is in the middle of a turn." }),
    info("t4", "claude-1", { children_working: ["t9"] }),
    info("t5", "claude-1", { conversation: "unknown" }),
  ];
  assert.equal(stays(infos[3]), "sub-agents working");
  assert.equal(stays(infos[4]), "conversation not found");
  assert.deepEqual(selectionSwitch(infos, "claude-2"), { addresses: ["t1"], why: null });
  // Every one that can move is on claude-1 already: nothing to queue.
  assert.deepEqual(selectionSwitch(infos.filter((i) => i.terminal !== "t2"), "claude-1"), { addresses: [], why: "all that can move are there already" });
  assert.deepEqual(selectionSwitch(infos.slice(2), "claude-2"), { addresses: [], why: "none can move" });
  assert.deepEqual(selectionSwitch(null, "claude-2"), { addresses: [], why: "none can move" });
});

test("a job's id is the time it was asked, and never one given out before", (t) => {
  let clock = Date.now() + 60000;
  t.mock.method(Date, "now", () => clock);
  const first = nextId();
  assert.equal(first, clock);
  // The first was taken and cleared, so the store no longer knows it.
  assert.deepEqual([nextId(), nextId(null)], [first + 1, first + 2]);
  // Above the job there now, which an earlier copy of the mod may have made.
  assert.equal(nextId({ id: first + 50 }), first + 51);
  clock -= 5000; // the clock was set back
  assert.equal(nextId(), first + 52);
  clock += 60000;
  assert.equal(nextId(), clock);
});

test("no job in the agents list makes its id by itself", () => {
  for (const f of ["main.js", "restore.js", "spaces.js", "machines.js"]) {
    const src = readFileSync(new URL(`../mods/cswap-agents/${f}`, import.meta.url), "utf8");
    assert.deepEqual(src.match(/\bid(:| =) (Math\.max\()?Date\.now\(\).*/g) ?? [], [], f);
  }
});

test("a pin a restore carried to a new terminal becomes a pin here, and its label goes", () => {
  const live = (address, labels = {}) => ({ address, state: "live", labels });
  const all = [
    live("t9", { [PIN_MOVED]: "1700" }),
    live("t8", { [PIN_MOVED]: "" }),
    live("vps/t7", { [PIN_MOVED]: "5" }),
    { address: "t6", state: "finished", labels: { [PIN_MOVED]: "6" } },
  ];
  assert.deepEqual(carriedPins(all, {}), { t9: 1700 });
  assert.equal(carriedPins(all, { t9: 1 }), null, "pinned here already");
  // Once it is a pin, the label is cleared; the pin label is written as usual.
  const chores = labelChores([all[0]], { pins: { t9: 1700 } });
  assert.deepEqual(chores.map((c) => c.labels), [[`${PINNED}=1700`, `${PIN_MOVED}=`]]);
  // Not before.
  assert.deepEqual(labelChores([all[0]], { pins: {} }).map((c) => c.labels), []);
});

// ------------------------------------------------------------ plain terminals

const shellProg = { key: "shell", name: "zsh", shell: true, agent: false };
const leafProg = { key: "program", name: "leaf", shell: false, agent: false };
const claudeProg = { key: "claude", name: "Claude Code", shell: false, agent: true };

test("one predicate says what a terminal is: cswap's own, a sleeper, an agent or plain", () => {
  const k = (extra) => ({ address: "t1", state: "live", program: shellProg, labels: {}, ...extra });
  assert.equal(kindOf(k({})), "plain");
  assert.equal(kindOf(k({ program: leafProg })), "plain");
  assert.equal(kindOf(k({ program: claudeProg })), "agent");
  assert.equal(kindOf(k({ status: "idle" })), "agent", "a status means an agent, even one herdr has no icon for");
  assert.equal(kindOf(k({}), { asleep: new Set(["t1"]) }), "sleeper");
  assert.equal(kindOf(k({ labels: { [UTILITY]: "1" } })), "utility");
  assert.equal(kindOf(k({ name: "cswap-dashboard" })), "utility", "a dashboard from before the label");
  assert.equal(kindOf(null), null);
});

test("cswap's own terminals are known the same way in the list, the pane header and the footer", () => {
  assert.equal(paneKind.UTILITY, UTILITY);
  assert.deepEqual([...paneKind.UTILITY_NAMES].sort(), [...UTILITY_NAMES].sort());
  assert.deepEqual(Object.values(DASHBOARDS).map((d) => d.name).sort(), [...UTILITY_NAMES].sort());
  // ✕ hides any terminal's pane; a mod's pane or a dashboard closes.
  assert.equal(paneKind.hidesOnClose({ terminal: "t1" }, { address: "t1", state: "live", program: shellProg }), true);
  assert.equal(paneKind.hidesOnClose({ terminal: "t2" }, { address: "t2", state: "live", program: claudeProg }), true);
  assert.equal(paneKind.hidesOnClose({ terminal: null, mod: "files" }, null), false);
  assert.equal(paneKind.hidesOnClose({ terminal: "t3" }, { address: "t3", state: "live", name: "fastgate-dashboard" }), false);
  // A terminal that ended leaves its pane to close: nothing is left to hide.
  assert.equal(paneKind.hidesOnClose({ terminal: "t4" }, { address: "t4", state: "finished", program: shellProg }), false);
  assert.equal(paneKind.hidesOnClose({ terminal: "t5" }, undefined), false);
});

test("a plain terminal with a pane is a row shaped like an agent's; cswap's own, sleepers and ended ones are not", () => {
  const sp = [{ id: "s1", name: "work", tabs: [{ id: "tb1", name: "1" }, { id: "tb2", name: "logs", named: true }] }];
  const all = [
    { address: "t1", state: "live", program: claudeProg, status: "idle" },
    { address: "t2", state: "live", program: shellProg, title: "~/src" },
    { address: "t3", state: "live", program: leafProg, title: "leaf: todo.md" },
    { address: "t4", state: "live", program: leafProg, labels: { [UTILITY]: "1" } },
    { address: "t5", state: "live", program: { key: "program", name: "cswap" } },
    { address: "t6", state: "finished", program: shellProg },
  ];
  const ps = [
    { pane: "p1", tab: "tb1", terminal: "t1", program: claudeProg, title: "Claude", focused: false },
    // A shell split beside an agent: a row of its own now.
    { pane: "p2", tab: "tb1", terminal: "t2", program: shellProg, title: "~/src", name: null, focused: true },
    { pane: "p3", tab: "tb2", terminal: "t3", program: leafProg, title: "leaf: todo.md", name: "todo", focused: false },
    { pane: "p4", tab: "tb2", terminal: "t4", program: leafProg },
    { pane: "p5", tab: "tb2", terminal: "t5", program: { key: "program", name: "cswap" } },
    { pane: "p6", tab: "tb2", terminal: "t6" },
    { pane: "p7", tab: "tb2", terminal: null, mod: "files" },
  ];
  const rows = plainRows(ps, sp, all, { asleep: new Set(["t5"]), listed: new Map([["t1", "idle"]]) });
  assert.deepEqual(rows.map((r) => r.address), ["t2", "t3"]);
  const [shell, leaf] = rows;
  assert.deepEqual(
    { pane: shell.pane, space: shell.space, space_name: shell.space_name, tab: shell.tab, tab_index: shell.tab_index, status: shell.status, plain: shell.plain, focused: shell.focused },
    { pane: "p2", space: "s1", space_name: "work", tab: "tb1", tab_index: 0, status: null, plain: true, focused: true },
  );
  assert.deepEqual({ tab_index: leaf.tab_index, tab_name: leaf.tab_name, pane_name: leaf.pane_name, program: leaf.program }, { tab_index: 1, tab_name: "logs", pane_name: "todo", program: leafProg });
  assert.deepEqual(plainRows([], sp, all), []);
});

test("an agent that has not reported yet is a row, and nothing agents() lists is a second one", () => {
  const sp = [{ id: "s1", name: "work", tabs: [{ id: "tb1", name: "1" }] }];
  const all = [
    // herdr knows claude, but it has sent no status yet.
    { address: "t1", state: "live", program: claudeProg, status: null },
    { address: "t2", state: "live", program: shellProg },
    { address: "t3", state: "live", program: claudeProg, status: "idle" },
  ];
  const ps = [
    { pane: "p1", tab: "tb1", terminal: "t1", program: claudeProg },
    { pane: "p2", tab: "tb1", terminal: "t2", program: shellProg },
    { pane: "p3", tab: "tb1", terminal: "t3", program: claudeProg },
    { pane: "p4", tab: "tb1", terminal: "t2", program: shellProg },
  ];
  // t3 is in agents(); a terminal herdr reports once a moment as plain is not added.
  const listed = new Map([["t3", "idle"], ["t2", "idle"]]);
  assert.deepEqual(plainRows(ps, sp, all, { listed }).map((r) => [r.address, r.plain]), [["t1", true]]);
  // Two panes on one terminal still give one row.
  assert.deepEqual(plainRows(ps, sp, all, { listed: new Map([["t3", "idle"]]) }).map((r) => r.address), ["t1", "t2"]);
});

test("a plain terminal's menu has what any terminal can do, and End last", () => {
  const ids = terminalItems().map((i) => i.id);
  assert.deepEqual(ids, ["copy", "rename", "right", "below", "hide", "openAs", "restore", "end"]);
  for (const agentOnly of ["switch", "restart", "sleep", "sub"]) assert.ok(!ids.includes(agentOnly));
  assert.deepEqual(terminalItems({ canUnpin: true }).map((i) => i.id).slice(-2), ["end", "unpin"]);
});

test("End finds what herdr's kill ends with a terminal: a child lives on only when it outlives its parent and has a pane or a space", () => {
  const all = [
    { address: "t1", state: "live", program: shellProg },
    // Hidden, dies with its parent: the kill and the core both end it.
    { address: "t2", state: "live", parent: "t1", name: "worker" },
    // A finished child is walked through to its live one.
    { address: "t3", state: "finished", parent: "t1" },
    { address: "t4", state: "live", parent: "t3", name: "leaf" },
    // A pane, dies with its parent: the kill stops, but the core ends it.
    { address: "t5", state: "live", parent: "t1" },
    // A space label, dies with its parent: the same.
    { address: "t6", state: "live", parent: "t1", labels: { "herdr.space": "s1" } },
    // Outlives its parent but hidden: the kill's walk ends it.
    { address: "t7", state: "live", parent: "t1", die_with_parent: false },
    { address: "t8", state: "live", parent: "t7" },
    // Outlives its parent and has a pane: it, and what is under it, live on.
    { address: "t9", state: "live", parent: "t1", die_with_parent: false },
    { address: "t10", state: "live", parent: "t9" },
    // Outlives its parent and has a space label: lives on too.
    { address: "t11", state: "live", parent: "t1", die_with_parent: false, labels: { "herdr.space": "s1" } },
  ];
  const paned = new Set(["t5", "t9"]);
  assert.deepEqual(endsWith("t1", all, paned).map((k) => k.address).sort(), ["t2", "t4", "t5", "t6", "t7", "t8"]);
  assert.deepEqual(endsWith("t10", all, paned), []);
});

test("ending a terminal asks first unless a shell waits at its prompt", () => {
  assert.equal(endAsks({ program: shellProg }), false);
  assert.equal(endAsks({ program: leafProg }), true);
  assert.equal(endAsks({ program: { key: "program", name: "node", shell: false } }), true);
  assert.equal(endAsks({ program: claudeProg, status: "idle" }), true);
  assert.equal(endAsks({}), true, "nothing known: ask");
  // A shell at its prompt that started a worker: ending it ends the worker.
  assert.equal(endAsks({ program: shellProg }, ["worker"]), true);
  assert.equal(endText("t5", "leaf"), "t5 is running leaf. Ending the terminal stops it. Hide keeps it running instead.");
  assert.equal(endText("t1", null, ["worker"]), "t1 is a shell at its prompt. worker, started from it, ends too. Ending the terminal stops them. Hide keeps them running instead.");
  assert.match(endText("t1", null, ["a", "b", "c", "d"]), /4 terminals started from it end too: a, b, c\u2026\./);
});

test("the Spaces popup counts what the list shows: agents, sleepers and plain terminals, not cswap's own", () => {
  const sp = [
    { id: "s1", name: "work", tabs: [{ id: "tb1" }] },
    { id: "s2", name: "play", tabs: [{ id: "tb2" }] },
  ];
  const ags = [{ address: "t1", space: "s1", status: "idle" }];
  const all = [
    { address: "t1", state: "live", program: claudeProg, status: "idle" },
    { address: "t2", state: "live", program: shellProg },
    { address: "t3", state: "live", program: leafProg, labels: { where: "play / logs" } },
    { address: "t4", state: "live", program: { key: "program", name: "cswap" }, labels: { [ASLEEP]: String(Math.floor(now / 1000)), where: "play / x" } },
    { address: "t5", state: "live", program: leafProg, labels: { [UTILITY]: "1", where: "play / x" } },
    { address: "t6", state: "finished", program: shellProg, labels: { where: "play / x" } },
    { address: "t7", state: "live", program: shellProg, status: "error" },
    { address: "box:t8", state: "live", program: shellProg, labels: { where: "play / x" } },
  ];
  const ps = [
    { pane: "p1", tab: "tb1", terminal: "t1" },
    { pane: "p2", tab: "tb1", terminal: "t2" },
    { pane: "p7", tab: "tb2", terminal: "t7" },
  ];
  const { count, errors } = spaceCounts({ ags, ps, sp, all, away: (a) => a.startsWith("box:") });
  assert.deepEqual(Object.fromEntries(count), { s1: 2, s2: 3 });
  assert.deepEqual([...errors], ["s2"]);
});

test("a plain terminal's restore choice is its label, and the default clears it", () => {
  assert.equal(RESTORE, "cswap.restore");
  assert.deepEqual(RESTORE_CHOICES.map((c) => c.id), ["default", "shell", "command", "none"]);
  assert.equal(restoreChoice({ labels: {} }), "default");
  assert.equal(restoreChoice({ labels: { [RESTORE]: "command" } }), "command");
  assert.equal(restoreChoice({ labels: { [RESTORE]: "none" } }), "none");
  assert.equal(restoreChoice({ labels: { [RESTORE]: "rerun" } }), "default", "a word cswap does not know");
  assert.equal(restoreChoice(null), "default");
  assert.equal(restoreLabel("shell"), "cswap.restore=shell");
  assert.equal(restoreLabel("default"), "cswap.restore=");
});

test("Don't restore turns herdr's keep off, and only leaving it turns keep back on", () => {
  assert.deepEqual(keepFor("default", "none"), ["keep", "--off"]);
  assert.deepEqual(keepFor("none", "none"), ["keep", "--off"], "a terminal labelled before keep was tied to the choice");
  for (const next of ["default", "shell", "command"]) {
    assert.deepEqual(keepFor("none", next), ["keep"], next);
    assert.equal(keepFor("shell", next), null, "keep is left as it is");
  }
});

test("a plain terminal set not to come back loses herdr's keep each time it gets a pane", () => {
  const none = { [RESTORE]: "none" };
  const all = [
    { address: "t1", state: "live", labels: none },
    { address: "t2", state: "live", labels: none },
    { address: "t3", state: "live", labels: {} },
    { address: "t4", state: "finished", labels: none },
    { address: "box/t5", state: "live", labels: none },
    { address: "t6", state: "live", labels: none, program: { agent: true, name: "claude" } },
    { address: "t7", state: "live", labels: none },
  ];
  const asleep = new Map([["t7", {}]]);
  const paneOf = new Map([["t1", "p1"], ["t3", "p3"], ["t4", "p4"], ["box/t5", "p5"], ["t6", "p6"], ["t7", "p7"]]);
  const first = unkeepShown(all, paneOf, new Map(), { asleep, now: 0 });
  assert.deepEqual(first.off, ["t1"], "not hidden t2, t3 set to come back, ended t4, another computer's, an agent or a sleeper");
  assert.deepEqual([...first.seen.keys()], ["t1"]);
  assert.deepEqual(unkeepShown(all, paneOf, first.seen, { asleep, now: 1 }).off, [], "same pane: done already");
  // A move between two renders: a new pane, never seen hidden.
  const moved = new Map([...paneOf, ["t1", "p9"]]);
  assert.deepEqual(unkeepShown(all, moved, first.seen, { asleep, now: 1 }).off, ["t1"]);
  const hidden = unkeepShown(all, new Map(), first.seen, { asleep, now: 1 });
  assert.deepEqual(hidden.off, []);
  assert.deepEqual(unkeepShown(all, paneOf, hidden.seen, { asleep, now: 2 }).off, ["t1"], "shown again");
  // herdr still says kept on the same pane: tried again, apart, a few times only.
  const kept = [{ address: "t1", state: "live", labels: none, keep: true }];
  let seen = first.seen;
  assert.deepEqual(unkeepShown(kept, paneOf, seen, { now: UNKEEP_GAP_MS - 1 }).off, [], "not on every render");
  const tries = [];
  for (let n = 1; n <= 5; n++) {
    const r = unkeepShown(kept, paneOf, seen, { now: n * UNKEEP_GAP_MS });
    tries.push(r.off.length);
    seen = r.seen;
  }
  assert.deepEqual(tries, [1, 1, 0, 0, 0], `${UNKEEP_TRIES} tries in all`);
  // A change away from none in flight is left to its own job.
  assert.deepEqual(unkeepShown(all, paneOf, new Map(), { asleep, skip: new Set(["t1"]) }).off, []);
});

test("hiding keeps every terminal but a plain one of this computer set not to come back", () => {
  const none = { [RESTORE]: "none" };
  assert.equal(keepsHidden({ address: "t1", labels: none }), false);
  assert.equal(keepsHidden({ address: "t1", labels: { [RESTORE]: "shell" } }), true);
  assert.equal(keepsHidden({ address: "t1", labels: {} }), true);
  assert.equal(keepsHidden(undefined), true, "one the list does not know yet is kept, as before");
  assert.equal(keepsHidden({ address: "t1", labels: none, program: { agent: true } }), true, "an agent run in that shell");
  assert.equal(keepsHidden({ address: "t1", labels: none }, { asleep: new Map([["t1", {}]]) }), true, "a sleeper");
  assert.equal(keepsHidden({ address: "box/t1", labels: none }), true, "another computer's");
});

test("On restore is offered for this computer's terminals only", () => {
  assert.ok(terminalItems().some((it) => it.id === "restore"));
  assert.ok(!terminalItems({ local: false }).some((it) => it.id === "restore"));
  assert.equal(terminalItems({ local: false }).length, terminalItems().length - 1);
});

test("every hc keep in the list goes through the restore choice", () => {
  const src = readFileSync(new URL("../mods/cswap-agents/main.js", import.meta.url), "utf8");
  const keeps = src.split("\n").filter((l) => /hc\(\[\s*(\.\.\.words|"keep")/.test(l));
  assert.equal(keeps.length, 3, keeps.join("\n"));
  assert.match(src, /hc\(\["keep", "--off", address\]\)/);
  assert.match(src, /this\.unkeepNone\(all, data\.ps, cx\);/);
  // render runs these spawns at once; a call starts only after render.
  for (const m of ["unkeepNone", "fixLabels"]) {
    const body = src.slice(src.indexOf(`  ${m}(`), src.indexOf("\n  }\n", src.indexOf(`  ${m}(`)));
    assert.match(body, /cx\.spawn\(async \(cx\) => \{[\s\S]*?await cx\.sleep\(1\);[\s\S]*?(ownCall|setLabels)\(/, m);
  }
  assert.match(src, /async function keepHidden\(address, cx, owner\) \{\n  if \(!keepsHidden\(/);
});

test("a reopened row gets its own name back, never its parent's tab name", () => {
  const helper = { name: "lint", parent: "t1", place: "work / lead", program: "sh" };
  assert.equal(reopenName(helper), "lint");
  assert.equal(reopenName({ ...helper, label: "Lint run" }), "Lint run");
  assert.equal(reopenName(helper, "checks"), "checks", "the tab it had, from the list's places");
  assert.equal(reopenName({ ...helper, space: "s1", place: "work / checks" }), "checks", "shown in a tab of its own");
  assert.equal(reopenName({ name: "x", parent: null, place: "work / notes" }), "notes");
  // A tab nobody named says nothing.
  assert.equal(reopenName({ name: "x", place: "work / 2" }), "x");
  assert.equal(reopenName({ place: "work / zsh", program: "zsh" }), null);
  assert.equal(reopenName({}), null);
});

test("a closed plain terminal's row says where it reopens and what it runs", () => {
  assert.equal(closedPlainTip({ cwd: "/home/me/src/app", policy: "shell" }, "2h"), "Closed, last seen 2h ago. Click to reopen it in app.");
  assert.equal(
    closedPlainTip({ cwd: "/home/me/notes", policy: "command", argv: ["leaf", "-w", "todo.md"] }),
    "Closed. Click to reopen it in notes and run leaf -w todo.md again.",
  );
  // A command kept out for a secret, or a shell row, runs nothing.
  assert.equal(closedPlainTip({ cwd: "/", policy: "command", argv: [] }), "Closed. Click to reopen it in /.");
  assert.equal(
    closedPlainTip({ cwd: "/srv", policy: "command", argv: [], refused: "its command was not saved: it may hold a secret (a header)" }),
    "Closed. Click to reopen it in srv as a shell: its command was not saved: it may hold a secret (a header).",
  );
});

test("a selection leaves a sleeping agent asleep", () => {
  const awake = { terminal: "t1", account: "claude-1", children_working: [] };
  const asleep = { terminal: "t2", account: "claude-1", asleep: true, children_working: [] };
  assert.equal(stays(asleep), "asleep");
  assert.deepEqual(selectionSwitch([awake, asleep], "claude-2").addresses, ["t1"]);
});
