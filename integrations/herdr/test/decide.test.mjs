// The agents list's row decisions, without a window:
//   node --test integrations/herdr/test/*.test.mjs
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  ASLEEP, AGENT, NAME, HERDR_PIN, UNKNOWN_AGENT, SPACE_GAP, HEAD_GAP,
  machineOf, sleepState, agentKind, heldProgram, tellingTitle, tabName, savedName, sleeperName,
  inheritedPins, prunedPins, labelChores, gapAbove, machineFoldKey,
  hiddenSet, shownWorld, renamedKeys, renamedAddresses, renamedFolds, machineRows, needsColor, statusColor,
  pendingKept, PENDING_NAME_MS, spaceByWhere, isSleeperArgv, remoteWakeRefusal, withErrors, renameRefusal,
} from "../mods/cswap-agents/decide.js";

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
