// Agents in grouped or priority views; parents take their most urgent sub-agent's place.
// A viewed done agent stays in Done until left.
// A right-click shows the account an agent runs on and moves it to another
// one: cswap stops the agent and starts it again there, same conversation.
// The same menu restarts an agent where it is, so an update takes hold.
// Ctrl+click (Cmd on a Mac) selects several agents; a right-click on one of
// them then acts on all of them: move them to an account, restart them, or
// close them.

import { View, div, image, svg } from "gpui-kit";
import { v_flex, h_flex, InputState, Input, ScrollHandle } from "gpui-base";
import { agents, terminals, panes, focused, spaces, machines, checking, run, theme, shared, setShared, setAgentOrder, openOverlay, closeOverlay, props, window, layout, layoutOptions, settings, hc, notify, exec, home, nextCommand, readTextFile, writeTextFile } from "herdr";
import { GOTO, icon, groupHead, foldMark, nextColors, machineList, machineHead, openSpaceMenu, initSpacesMenu, spacesMenu, spacesMenuHeight, hiddenMachines } from "./spaces.js";
import { MACHINE_ICONS, choiceOf, machineIcon } from "./machine-icons.js";
import { initMachinesMenu, machinesMenu, machinesMenuHeight } from "./machines.js";
import { RESTORE, initRestoreDialog, notTaken, restoreDialog, runRestore } from "./restore.js";
import { NO_SPACE, bySpace, duration, placeNames, savedSpace, sections } from "./groups.js";
import { TraceLog, traceLine, firstLine } from "./trace.js";
import { NAMES, agentName, givenName, labelOf as ownerLabel, loneTabLabel, nameSources, programNames, recordOf, settleName } from "./names.js";
import {
  ASLEEP, AGENT, NAME, PINS, PINNED, PINS_INHERITED, NAMES_LABELLED, WAKE_MAX_MS, WAKE_KEY, SUB_H, ROW_H, GROUP_GAP,
  machineOf, sleepState, agentKind, heldProgram, tellingTitle, tabName, savedName, sleeperName, sleeperTitle,
  inheritedPins, carriedPins, prunedPins, togglePin, splitPinned, labelChores, gapAbove, machineFoldKey, shownWorld, statusColor,
  kindOf, plainRows, endAsks, endsWith, endText, terminalItems, UTILITY,
  RESTORE_CHOICES, restoreChoice, restoreLabel, closedPlainTip, reopenName, keepFor, keepsHidden, unkeepShown,
  pendingKept, spaceByWhere, remoteWakeRefusal, withErrors, working, stays, selectionSwitch, nextId, BUSY, newRun, busyStart, busyEnd, busyNext, busyOverdue, lateVerdict, CswapRunner, ownCall, SWITCH_MS, SLEEP_MS, BUSY_MARGIN_MS, PROBE_MS } from "./decide.js";

// A sub-agent a menu asked for: started under an agent, which is told about it.
const SPAWN = "cswap.spawn";
// Names remembered per terminal: { address: name }. Used for sub-agents,
// hidden agents, split panes, and whenever a top-level agent moves between tabs
// so its row title never changes or disappears when a tab closes. This record
// is this computer's; each name also goes on its terminal as the cswap.name
// label, so the lists on other computers show the same name.
// Names given here whose label has not come back yet: address → name ("" cleared),
// and when each was given (decide.js pendingKept).
const PENDING_NAMES = new Map();
const PENDING_AT = new Map();
const nameOf = (address, k = terminals().find((x) => x.address === address)) => savedName(address, k, shared(NAMES), PENDING_NAMES);

// Set labels on a terminal, on whichever computer it runs. Best effort: a
// failure leaves the label as it was. Never during `herdr-app check`. With
// `cx`, hc starts in a call of that cx's copy (ownCall): the list passes its
// own cx and itself as `owner`, so a closing popup never takes the write
// with it.
function setLabels(address, labels, cx = null, owner = undefined) {
  if (checking() || !address || !labels.length) return Promise.resolve(false);
  const label = () => hc(["label", address, ...labels]);
  return (cx ? ownCall(cx, label, owner) : label()).then((r) => r.code === 0, () => false);
}

// Keep a terminal that leaves its pane, so it lives on hidden: unless it is
// a plain one set not to come back ("Don't restore" turned its keep off).
// `owner`: the list, whose `asleep` says which terminals sleep. Best effort.
async function keepHidden(address, cx, owner) {
  if (!keepsHidden(terminals().find((k) => k.address === address), { asleep: owner?.asleep })) return;
  try { await ownCall(cx, () => hc(["keep", address]), owner); } catch { /* best effort */ }
}

// Put a name on this computer's own terminal, where every computer's list
// reads it. Only the owner writes a terminal's labels: another computer's
// terminal keeps its name in this computer's record only. Until the label
// comes back, the name given here wins (PENDING_NAMES).
function labelName(address, name, cx = null, owner = undefined) {
  if (machineOf(address)) return;
  const want = typeof name === "string" ? name.trim() : "";
  const have = (terminals().find((k) => k.address === address)?.labels?.[NAME] ?? "").trim();
  if (have === want) { PENDING_NAMES.delete(address); PENDING_AT.delete(address); return; }
  // Already on its way.
  if (PENDING_NAMES.get(address) === want) return;
  PENDING_NAMES.set(address, want);
  PENDING_AT.set(address, Date.now());
  setLabels(address, [`${NAME}=${want}`], cx, owner).then((ok) => {
    if (!ok && PENDING_NAMES.get(address) === want) { PENDING_NAMES.delete(address); PENDING_AT.delete(address); }
  });
}

function rememberName(address, name, cx = null, owner = undefined) {
  const cleanName = typeof name === "string" ? name.trim() : "";
  if (!address || !cleanName) return;
  const cur = shared(NAMES) ?? {};
  if (cur[address] !== cleanName) setShared(NAMES, { ...cur, [address]: cleanName });
  labelName(address, cleanName, cx, owner);
}

// A name given here gives way to its label once the label comes back, or
// after a while (decide.js pendingKept).
function prunePendingNames(all, now = Date.now()) {
  for (const [address, name] of PENDING_NAMES) {
    if (pendingKept(name, PENDING_AT.get(address) ?? 0, all.find((x) => x.address === address), now)) continue;
    PENDING_NAMES.delete(address);
    PENDING_AT.delete(address);
  }
}

// An agent's shown name, by the one rule every place uses (names.js
// agentName): the name someone gave it (saved, its tab when alone in it, its
// pane's), else what it says of itself.
function shownNameOf(address, ps = panes(), sp = spaces(), all = terminals()) {
  const k = all.find((x) => x.address === address);
  const p = ps.find((x) => x.terminal === address) ?? null;
  const tab = p ? sp.flatMap((s) => s.tabs).find((tb) => tb.id === p.tab) ?? null : null;
  const alone = p ? ps.filter((x) => x.tab === p.tab).length === 1 : false;
  return agentName({ address, k, p, tab, alone, names: shared(NAMES) });
}
// The space a terminal was last shown in, on its own machine (decide.js).
const spaceOf = (k, sp = spaces()) => spaceByWhere(sp, k);

// A switch or a restart a menu asked for. The list does the work, because it
// stays when the menu closes; whichever copy of the list sees the request
// first takes it. A restart is a job with `restart` set and no account key.
const SWITCH = "cswap.switch";

// A menu's word to the list that the selection is over.
const CLEAR = "cswap.clear";

// Sleep: a menu's request to put an agent to sleep or wake it, `{ id,
// address, wake }`. The list does the work, as with a switch.
const SLEEP = "cswap.sleep";
// Views & placement: `{ pinned, arranged, peeks }` and park/place/sidePeek/tab
// jobs run by this long-lived list.
const VIEWS = "cswap.views";
const PLACE = "cswap.place";
// A name the rename dialog gave, for the list to write as a label: { id,
// address, name }. The dialog closes at once, and a write it started would
// close with it.
const RENAME = "cswap.rename";
// A plain terminal's restore choice, handed from its menu to the list:
// { id, address, choice }.
const POLICY = "cswap.policy";
const WAKING = "cswap.waking";
const MODES = ["side", "center", "full"];
const MODE_LABELS = { side: "Side peek", center: "Center peek", full: "Full page" };
const LOG_MAX = 20;
const ARRANGED_VER = 2;
const PLACE_TIMEOUT = 8000;

const paneMachine = (p, sp = spaces()) => {
  const s = sp.find((x) => x.tabs.some((tb) => tb.id === p.tab));
  return s ? (s.machine ?? null) : machineOf(p.pane);
};
const onlyPane = (p, ps = panes(), sp = spaces()) => {
  const s = sp.find((x) => x.tabs.some((tb) => tb.id === p.tab));
  return (s?.tabs.length ?? 0) <= 1 && ps.filter((x) => x.tab === p.tab).length <= 1;
};
const isSubTerm = (address, all = terminals()) => {
  const k = all.find((x) => x.address === address);
  return Boolean(k?.parent && all.some((p) => p.address === k.parent && p.state === "live"));
};
function modeOf(address, all = terminals()) {
  const own = shared(VIEWS)?.pinned?.[address];
  if (MODES.includes(own)) return own;
  const sub = isSubTerm(address, all);
  const chosen = layoutOptions()[sub ? "subagents_open_as" : "agents_open_as"];
  return MODES.includes(chosen) ? chosen : sub ? "center" : "full";
}
function saveViews(change) {
  const v = shared(VIEWS) ?? {};
  const next = {
    pinned: { ...(v.pinned ?? {}) },
    arranged: [...(v.arranged ?? [])],
    peeks: { ...(v.peeks ?? {}) },
  };
  change(next);
  next.arranged = next.arranged.filter((e) => e?.v >= ARRANGED_VER);
  const live = new Set(terminals().filter((k) => k.state === "live").map((k) => k.address));
  if (live.size) {
    for (const a of Object.keys(next.pinned)) if (!live.has(a)) delete next.pinned[a];
    for (const a of Object.keys(next.peeks)) if (!live.has(a)) delete next.peeks[a];
    next.arranged = next.arranged.filter((e) => live.has(e.placed));
  }
  next.arranged = next.arranged.slice(-LOG_MAX);
  setShared(VIEWS, next);
}
// Pin how an agent opens (its Open as menu); null unpins it, so it follows
// the setting again. Pinning also leaves any split it was arranged in.
function setMode(address, mode) {
  if (mode !== null && !MODES.includes(mode)) throw new Error(`Unknown view mode: ${mode}`);
  saveViews((v) => {
    if (mode === null) delete v.pinned[address];
    else v.pinned[address] = mode;
    v.arranged = v.arranged.filter((e) => e.placed !== address);
  });
}
const pinnedMode = (address) => {
  const own = shared(VIEWS)?.pinned?.[address];
  return MODES.includes(own) ? own : null;
};
// The split a terminal was last arranged in; stops at a replace (`center`).
function arrangedFor(address, ps = panes()) {
  const log = shared(VIEWS)?.arranged ?? [];
  for (let i = log.length - 1; i >= 0; i--) {
    const e = log[i];
    if (!(e?.v >= ARRANGED_VER) || e.placed !== address) continue;
    if (e.zone === "center") return null;
    const beside = ps.find((p) => p.terminal === e.beside);
    return beside ? { pane: beside.pane, beside: beside.terminal, zone: e.zone } : null;
  }
  return null;
}
function forgetPeek(address) {
  if (!address || !shared(VIEWS)?.peeks?.[address]) return;
  saveViews((v) => { delete v.peeks[address]; });
}
let LAST_VP = null;
function viewport() {
  try {
    const size = globalThis.window?.viewport_size?.();
    if (size?.width > 0 && size?.height > 0) {
      LAST_VP = { width: size.width, height: size.height };
      return LAST_VP;
    }
  } catch { /* fall back to cached render viewport */ }
  return LAST_VP;
}
function areaRectFallback() {
  const vp = viewport();
  if (!vp) return null;
  const root = layout();
  const z = Number(settings()?.zoom) || 1;
  const shownNode = (n) => Boolean(n) && !n.hidden;
  const padOf = (n) => (Array.isArray(n?.padding) ? n.padding[0] : (n?.padding ?? 0));
  const sidebar = find(root, "sidebar");
  const tabs = find(root, "tabs");
  const body = find(root, "work-body");
  const panel = find(root, "panel");
  const status = find(root, "status");
  const pad = padOf(body);
  const x = ((shownNode(sidebar) ? (sidebar.size?.px ?? 0) + (root?.divider?.width ?? 0) : 0) + pad) * z;
  const y = ((shownNode(tabs) ? tabs.size?.px ?? 0 : 0) + pad) * z;
  const right = vp.width - (pad + (shownNode(panel) ? (panel.size?.px ?? 0) + (body?.gap ?? 0) : 0)) * z;
  const bottom = vp.height - ((shownNode(status) ? status.size?.px ?? 0 : 0) + pad) * z;
  if (right <= x || bottom <= y) return null;
  return { x, y, w: right - x, h: bottom - y };
}
async function waitUntil(cx, pred, timeoutMs = PLACE_TIMEOUT) {
  const end = Date.now() + timeoutMs;
  while (Date.now() < end) {
    if (pred()) return true;
    await cx.sleep(60);
  }
  return pred();
}

// Where each agent's tab last sat: { address: { space, index, tab, at } }, so
// an agent whose terminal ended goes back to its place when it is reopened.
const PLACES = "cswap.places";
const PLACES_MAX = 300;
const closedPlaceHint = (row, places) => {
  const hint = places[row.terminal];
  return hint?.at < (row.last_seen + 1) * 1000 ? hint : null;
};
// Pins are this computer's own: { address: ms }. Herdr's terminal.pin label
// would show on every computer that looks at the terminal.
const pinsHere = () => shared(PINS) ?? {};

// A trace of what this mod asks of cswap and how each switch request
// travels (trace.js), in ~/.cswap/logs/herdr-list.log; `cswap herdr trace`
// prints it. Every copy adds lines (module code is shared), and the list
// writes them once a second (flushTrace). Never while herdr checks the mod.
const TRACE_DIR = () => `${home()}/.cswap/logs`;
const TRACE_FILE = () => `${TRACE_DIR()}/herdr-list.log`;
const TRACE = new TraceLog({
  read: () => readTextFile(TRACE_FILE()),
  write: (text, old) => writeTextFile(TRACE_FILE(), text, old),
  mkdir: () => exec("mkdir", ["-p", TRACE_DIR()], { timeout: 5000 }).then((r) => {
    if (r.code !== 0) throw new Error(firstLine(r.stderr) || "mkdir failed");
  }),
});
function trace(event, fields) {
  if (checking()) return;
  TRACE.add(traceLine(Date.now(), event, fields));
}

// cswap's commands, run once each from a cswap found by its version (see
// CswapRunner). One runner for every copy of this mod: it keeps only the
// found path, never a promise a closing copy could leave pending. With `cx`,
// each program starts in a call of that cx's copy (ownCall): the list passes
// its own, so its commands never belong to a popup, and names itself as the
// call's `owner`. `run` names the command in the trace: a busy row's run.
// The trace has the command (cmd.start, cmd.end or cmd.fail) and each
// program it started: exec.queued when it waits for its call, exec.start
// when it really starts, exec.exit or exec.reject when it ends.
let lastExec = null;
const runner = new CswapRunner(() => ["cswap", `${home()}/.local/bin/cswap`, `${home()}/.cargo/bin/cswap`], (bin, args, opts) => {
  lastExec = [bin, ...args].join(" ");
  return exec(bin, args, opts);
});
let cmdCount = 0;
async function cswap(args, timeout = 30000, cx = null, { owner, run } = {}) {
  const id = run ?? `c${++cmdCount}`;
  const t0 = Date.now();
  trace("cmd.start", { run: id, args: args.join(" "), timeout, owned: cx ? (owner ? "view" : "running") : "none" });
  const start = (f) => {
    if (cx) trace("exec.queued", { run: id });
    const go = () => {
      const s = Date.now();
      lastExec = null;
      const p = f();
      trace("exec.start", { run: id, cmd: lastExec, waited: cx ? s - t0 : null });
      Promise.resolve(p).then(
        (r) => trace("exec.exit", { run: id, code: r?.code, ms: Date.now() - s, err: firstLine(r?.stderr) }),
        (e) => trace("exec.reject", { run: id, ms: Date.now() - s, err: firstLine(e?.message ?? e) }),
      );
      return p;
    };
    return cx ? ownCall(cx, go, owner) : go();
  };
  try {
    const r = await runner.run(args, timeout, start);
    trace("cmd.end", { run: id, code: r?.code, ms: Date.now() - t0, err: r?.code ? firstLine(r?.stderr || r?.stdout) : null });
    return r;
  } catch (e) {
    trace("cmd.fail", { run: id, ms: Date.now() - t0, err: firstLine(e?.message ?? e) });
    throw e;
  }
}

// The rows at work (switching, restarting, falling asleep), as every window
// sees them.
const busyRows = () => {
  const rows = shared(BUSY);
  return rows && typeof rows === "object" ? rows : {};
};
const busyWord = (address) => busyRows()[address]?.word ?? null;
// How long a row may wait for cswap to be found before its command starts.
const probeRoom = () => (runner.known() ? 0 : PROBE_MS);

// cswap's own words for a failure, without its name in front.
const complaint = (r) => (r.stderr || r.stdout || "cswap failed").replace(/^cswap:\s*/, "").trim();


// The selected agents a restart can take now: on this machine, known to
// cswap, between turns, in a conversation cswap can find, and with no
// sub-agent at work.
const restartable = (infos) => (infos ?? []).filter(i => !stays(i));

function find(node, id) {
  if (node?.id === id) return node;
  for (const child of node?.children ?? []) {
    const found = find(child, id);
    if (found) return found;
  }
  return null;
}

// The sidebar's rail goes by its width, not a flag: dragging its edge narrows it too.
const narrow = () => (find(layout(), "sidebar")?.size?.px ?? Infinity) < 160;

// To the rail (on macOS wide enough for the traffic lights), or back to the width it had.
function toggleSidebar() {
  const width = find(layout(), "sidebar")?.size?.px;
  if (!narrow()) setShared("sidebar.width", width);
  // Mods edited before the rail went by width still read the flag.
  setShared("sidebar.collapsed", !narrow());
  run("layout.resize", { id: "sidebar", px: narrow() ? (shared("sidebar.width") ?? 268) : window()?.platform === "macos" ? 76 : 44 });
}

function lead(tab, all = panes()) {
  const mine = all.filter(p => p.tab === tab.id && p.terminal);
  return mine.find(p => p.program?.agent) ?? mine.find(p => p.focused) ?? mine[0];
}

// A tab's row title: the agent's telling title (decide.js tellingTitle, the
// one test awake and sleeping rows share) unless someone named the tab.
function title(tab, l) {
  const telling = tellingTitle(l?.title, l?.program);
  return (tab.name === l?.program?.name || !tab.named) && telling ? telling : tab.name;
}
// An error needs you as much as a question does; its mark tells them apart.
const RANK = { error: 4, blocked: 4, done: 3, working: 2, idle: 1 };
// What a group's header counts when folded, and its most urgent agent's state.
const groupTotal = (g) => (g.members?.length ?? 0) + (g.sleepers?.length ?? 0) + (g.tabs?.length ?? 0) + (g.hidden?.length ?? 0) + (g.closed?.length ?? 0);
// `top` is the model's: the most urgent state in its rows' trees, so a plain
// terminal's sub-agent that needs you shows on the folded space.
const urgent = (xs) => xs.reduce((m, s) => ((RANK[s] ?? 0) > (RANK[m] ?? 0) ? s : m), null);
const groupTop = (g) => ("top" in g ? g.top : urgent((g.members ?? []).map((a) => a.status)));
// A sub-agent without a pane isn't in agents(): its raw word, error kept apart
// from needing input. It's never done: it reports to its parent, and the parent's
// done is the news. One with a pane of its own is in agents(), and its done is
// news like any agent's.
const kidStatus = (k, listed) => {
  const s = listed.get(k.address) ?? k.status;
  return s === "done" && !listed.has(k.address) ? "idle" : s;
};
const SORTS = [
  { id: "priority", label: "Priority", icon: "clock" },
  { id: "grouped", label: "Grouped by space", icon: "layers" },
];
const sortOf = () => SORTS.find((s) => s.id === shared("agents.sort")) ?? SORTS[0];
const SECTION = { 4: "Needs you", 3: "Done", 2: "Working", 1: "Idle" };
const SECTION_STATUS = { 4: "blocked", 3: "done", 2: "working" };

export default class Agents extends View {
  init(_props, cx) {
    if (props()?.rename) {
      this.text = props().value ?? "";
      this.input = InputState.new({ value: this.text });
      if (this.text) this.input.set_selected_range({ start: 0, end: this.text.length });
      this.input.on("change", (_e, cx) => { this.text = this.input.value(); cx.notify(); });
      this.input.on("submit", () => this.saveName());
      this.input.focus();
      cx.timer.after(600, () => this.input.focus());
      this.menuHandle = cx.focus_handle();
      return;
    }
    if (props()?.agentAddress) {
      this.menuIndex = -1;
      this.confirmIndex = 0;
      this.menuHandle = cx.focus_handle();
      this.menuHandle.focus();
      // The first menu asks cswap which account the agent runs on.
      // A plain terminal has no account to ask about.
      if (!props().confirmClose && !props().confirmEnd && !props().plain && !props().accounts && !props().openAsMenu && !props().restoreMenu) props().group ? this.loadGroup(cx) : this.loadAccount(cx);
      return;
    }
    if (props()?.sortMenu) return;
    if (props()?.spacesMenu) { viewDragEnd(); initSpacesMenu(this, cx); return; }
    if (props()?.machinesMenu) { viewDragEnd(); initMachinesMenu(this, cx, { cswap, complaint }); return; }
    if (props()?.restore) { viewDragEnd(); initRestoreDialog(this, cx, { cswap }); return; }
    // Folded spaces, groups and agents, kept across reloads and restarts.
    this.folded = new KeptSet("cswap.folded");
    // The list scrolls to a space the Spaces popup asks for.
    this.scroll = ScrollHandle.new();
    // Each agent's last state and when it changed (ms), kept across restarts.
    this.changed = JSON.parse(localStorage.getItem("changed") ?? "{}");
    // Pins an older version kept here, before pins were herdr labels: taken over once.
    try { this.legacyPins = JSON.parse(localStorage.getItem("pins") ?? "[]"); } catch { this.legacyPins = []; }
    // Label writes asked for once this session, so a failing one is not retried on every render.
    this.labelsAsked = new Set();
    // Agents picked with Ctrl+click, for one action on all of them.
    this.selected = new Set();
    // The accounts view: each agent's account in place of its time and status.
    // Off at every start: it is something to glance at, not a way to work.
    this.showAccounts = false;
    this.accountOf = new Map();
    // Sleeping agents: shown asleep (address → seconds since it fell asleep),
    // cswap's last look at them, and the ones being woken now (address → started ms).
    this.asleep = new Map();
    this.asleepKey = "";
    this.lsAsleep = null;
    this.lsAt = 0;
    this.waking = new Map();
    this.wakingAgent = new Map();
    this.placeQueue = [];
    this.placing = false;
    // Agents whose terminal ended (`cswap herdr closed`), listed where they
    // were until reopened or forgotten, and the ones being reopened now.
    this.closed = [];
    this.closedKey = "";
    this.reopening = new Set();
    this.lastAgents = null;
    if (!checking()) this.loadClosed(cx);
    // The trace's writer: lines wait in memory until this writes them.
    if (!checking()) {
      trace("list.start", { cswap: runner.bin });
      this.traceTimer = cx.timer.every(1000, (cx) => this.flushTrace(cx));
    }
    this.justDraggedAt = 0;
    this.sidebarWidthReady = false;
    this.lastSidebarPx = null;
    // Clear stale session-only shared state and restore the user's sidebar
    // width once on load (installing a layout resets the sidebar to 268 px).
    if (!checking()) {
      cx.spawn(async (cx) => {
        const cur = shared(VIEWS);
        const staleArranged = (cur?.arranged ?? []).some((e) => !(e?.v >= ARRANGED_VER));
        const hasOldSide = Boolean(cur?.side || cur?.sideOverlay || cur?.sideRect);
        if (hasOldSide || staleArranged) {
          saveViews(() => {});
        }
        if (shared(WAKING)?.length) setShared(WAKING, []);
        const sb = find(layout(), "sidebar");
        const curPx = sb?.size?.px;
        const savedPx = Number(shared("sidebar.width"));
        if (sb && !sb.hidden && curPx >= 160 && Number.isFinite(savedPx) && savedPx >= 160 && savedPx <= 480 && Math.round(curPx) !== Math.round(savedPx)) {
          run("layout.resize", { id: "sidebar", px: Math.round(savedPx) });
          await cx.sleep(200);
        }
        this.lastSidebarPx = Math.round(find(layout(), "sidebar")?.size?.px ?? 0);
        this.sidebarWidthReady = true;
      });
    }
    // Hidden agents (no pane, still running) show greyed under their space;
    // the eye in the header leaves them out. Kept across restarts.
    this.showHidden = localStorage.getItem("showHidden") !== "false";
    this.startTick(cx);
    // Keys can flip the view and open the Spaces popup too: "<keys>":
    // "cswap-agents.accounts" or "cswap-agents.spaces" in keys.json. The
    // footer's Spaces row sends the second.
    cx.spawn(async cx => {
      for (;;) {
        const command = await nextCommand();
        if (command === "accounts") this.toggleAccounts(cx);
        else if (command === "spaces") this.openSpaces();
        else if (command === "machines") this.openMachines();
        cx.notify();
      }
    });
  }

  // Every 30 seconds: the times on the rows move on, and the accounts view
  // reads cswap again, as it does while any agent sleeps. Stopped while the
  // window is not on screen; render starts it again.
  startTick(cx) {
    if (this.tick || window()?.visible === false) return;
    this.tick = cx.timer.every(30000, (cx) => {
      if (window()?.visible === false) { this.tick?.cancel(); this.tick = null; return; }
      if (this.showAccounts || this.labelKey) this.loadAccounts(cx);
      cx.notify();
    });
  }

  openSpaces() {
    viewDragEnd();
    openOverlay({ mod: "cswap-agents", kind: "popup", width: 280, height: spacesMenuHeight(), props: { spacesMenu: true } });
  }

  // The footer's Machines row: every machine, on/off, hidden here, rename, delete.
  openMachines() {
    viewDragEnd();
    openOverlay({ mod: "cswap-agents", kind: "popup", width: 360, height: machinesMenuHeight(), props: { machinesMenu: true } });
  }

  // Stamps agents whose state changed. Done and idle count as one: looking at a
  // finished agent turns done into idle, and looking isn't the agent doing anything.
  track(list, now, extra = []) {
    let dirty = false;
    const seen = new Set();
    for (const a of list) {
      seen.add(a.address);
      const s = a.status === "done" ? "idle" : a.status;
      if (this.changed[a.address]?.s === s) continue;
      this.changed[a.address] = { s, at: now };
      dirty = true;
    }
    for (const k of extra) {
      seen.add(k.address);
      const raw = k.status === "error" ? "blocked" : k.status === "done" ? "idle" : k.status;
      if (!raw || this.changed[k.address]?.s === raw) continue;
      this.changed[k.address] = { s: raw, at: now };
      dirty = true;
    }
    if (!dirty) return;
    this.changedRev = (this.changedRev ?? 0) + 1;
    // Gone and old: the list alone is empty right after a start.
    for (const [k, c] of Object.entries(this.changed)) if (!seen.has(k) && now - c.at > 30 * 86400000) delete this.changed[k];
    localStorage.setItem("changed", JSON.stringify(this.changed));
  }

  // Pins are this computer's (cswap.pins). Once, it takes over its own
  // terminals' herdr.pinned labels and the list an older version kept here.
  // The labels stay: herdr's own lists and its phone app read them. A pin
  // ends with its terminal, and waits while the terminal's computer is out of reach.
  keepPins(all, cx) {
    if (checking() || this.pinsBusy) return;
    const inherit = shared(PINS_INHERITED) ? null : inheritedPins(all, this.legacyPins);
    const carried = carriedPins(all, pinsHere());
    if (!inherit && !carried && !prunedPins(pinsHere(), all)) return;
    this.pinsBusy = true;
    cx.spawn(() => {
      try {
        const next = { ...pinsHere(), ...(carriedPins(terminals(), pinsHere()) ?? {}) };
        if (inherit && !shared(PINS_INHERITED)) {
          const now = Date.now();
          for (const address of inherit) next[address] ??= now;
        }
        setShared(PINS, prunedPins(next, terminals()) ?? next);
        if (inherit) {
          setShared(PINS_INHERITED, true);
          localStorage.removeItem("pins");
          this.legacyPins = [];
        }
      } finally {
        this.pinsBusy = false;
      }
    });
  }

  // The labels this computer fixes on its own terminals, so the lists on other
  // computers read what this one knows: a sleeper's agent, the end of an
  // asleep label left on a running agent, and (once) the names kept here. And
  // the pins, for this computer's cswap: a changed one is saved a moment later,
  // so a restore knows it even when its terminal is gone.
  fixLabels(all, cx) {
    if (checking()) return;
    const backfill = !shared(NAMES_LABELLED) && all.some((k) => k.state === "live" && !machineOf(k.address));
    const chores = labelChores(all, { names: backfill ? shared(NAMES) ?? {} : null, ls: this.lsAsleep, pins: shared(PINS_INHERITED) ? pinsHere() : null })
      .filter((c) => !this.labelsAsked.has(c.key));
    if (!chores.length && !backfill) return;
    for (const c of chores) this.labelsAsked.add(c.key);
    if (chores.some((c) => c.labels.some((l) => l.startsWith(`${PINNED}=`)))) this.saveSoon(cx);
    cx.spawn(async (cx) => {
      // spawn runs at once, inside render, where a call never starts (see
      // takeJob): leave render first.
      await cx.sleep(1);
      if (backfill) setShared(NAMES_LABELLED, true);
      for (const c of chores) await setLabels(c.address, c.labels, cx, this);
    });
  }

  since(a) {
    return this.changed[a.address]?.at ?? 0;
  }

  // Looking at a done agent makes it idle; it stays with Done until you leave
  // it rather than drop away under you. Any other change moves it at once.
  hold(list) {
    const cur = list.find((a) => a.focused);
    const same = cur && cur.address === this.held?.address;
    // Arriving, or any change but done turning idle, sets what it was.
    if (!same || cur.status !== "idle") this.held = cur ? { address: cur.address, rank: RANK[cur.status] ?? 0 } : null;
  }

  rank(a) {
    const sawDone = a.address === this.held?.address && this.held.rank === RANK.done && a.status === "idle";
    return sawDone ? RANK.done : RANK[a.status] ?? 0;
  }

  sortMenu(t) {
    const on = sortOf().id;
    return v_flex()
      .w_full()
      .p(5)
      .bg(t.popover)
      .text_size(12.8)
      .child(div().px(8).pt(4).pb(6).text_size(11).text_color(t.dim).child("Sort agents"))
      .children(SORTS.map((s) => h_flex()
        .id(`sort-${s.id}`)
        .h(31)
        .px(8)
        .gap(9)
        .rounded(7)
        .items_center()
        .text_color(t.foreground)
        .hover((el) => el.bg(t.hover))
        .on_click(() => {
          setShared("agents.sort", s.id);
          closeOverlay(props().overlay);
        })
        .child(svg(`mods/workspace-chrome/${s.icon}.svg`).size(14).flex_none().text_color(t.muted))
        .child(div().flex_1().child(s.label))
        .when(s.id === on, (el) => el.child(svg("mods/workspace-chrome/check.svg").size(14).flex_none().text_color(t.foreground)))));
  }

  // A right-click on a selected agent is about the whole selection; anywhere
  // else it is about that one agent, and the selection is dropped.
  // `extra`: more props for the menu, such as `asleep` for a sleeping agent.
  openAgentMenu(address, cx, extra = null) {
    cx.stop_propagation();
    viewDragEnd();
    if (this.selected.size > 1 && this.selected.has(address)) {
      openOverlay({ mod: "cswap-agents", kind: "popup", width: 264, height: 173, props: { agentAddress: address, group: [...this.selected] } });
      return;
    }
    if (this.selected.size) { this.selected.clear(); cx.notify(); }
    const canUnpin = pinsHere()[address] != null;
    // A plain terminal gets the menu without the agent's items (terminalMenu).
    const k = terminals().find((x) => x.address === address);
    if (!extra?.asleep && kindOf(k, { asleep: this.asleep }) === "plain") {
      const items = terminalItems({ canUnpin, local: !machineOf(address) }).length;
      // 31 px an item, 9 a line between groups, and the padding.
      openOverlay({ mod: "cswap-agents", kind: "popup", width: 264, height: 8 + items * 31 + 2 * 9 + 5, props: { agentAddress: address, plain: true, canUnpin } });
      return;
    }
    openOverlay({ mod: "cswap-agents", kind: "popup", width: 264, height: canUnpin ? 403 : 372, props: { agentAddress: address, ...extra, canUnpin } });
  }

  // Ctrl+click (Cmd on a Mac) puts an agent in the selection or takes it
  // out. A plain click drops the selection and does what it always did.
  pick(address, e, cx) {
    if (!(e?.modifiers?.control || e?.modifiers?.platform)) {
      if (this.selected.size) { this.selected.clear(); cx.notify(); }
      return false;
    }
    this.selected.has(address) ? this.selected.delete(address) : this.selected.add(address);
    cx.notify();
    return true;
  }

  // What cswap knows about each selected agent; one it cannot place says why.
  loadGroup(cx) {
    cx.spawn(async cx => {
      this.groupInfo = await Promise.all(props().group.map(async address => {
        if (machineOf(address)) return { terminal: address, error: "on another machine" };
        try {
          const r = await cswap(["herdr", "info", address, "--json"]);
          return r.code === 0 ? JSON.parse(r.stdout) : { terminal: address, error: "no cswap account" };
        } catch { return { terminal: address, error: "cswap not found" }; }
      }));
      cx.notify();
    });
  }

  // The accounts of the selection's agent, where the group menu was.
  openGroupAccountMenu(cx) {
    cx.stop_propagation();
    const infos = this.groupInfo;
    const first = infos?.find(i => !i.error);
    if (!first) return;
    const staying = infos.filter(stays).length;
    closeOverlay(props().overlay);
    openOverlay({
      mod: "cswap-agents", kind: "popup", width: 340,
      height: 44 + first.accounts.length * 31 + (staying ? 10 + staying * 19 : 0),
      props: { agentAddress: this.menuAddress(), group: props().group, accounts: first, infos },
    });
  }

  // Hand the restart of every selected agent that can restart to the list.
  requestRestartGroup(cx) {
    cx.stop_propagation();
    const addresses = restartable(this.groupInfo).map(i => i.terminal);
    closeOverlay(props().overlay);
    if (addresses.length) setShared(SWITCH, { id: nextId(shared(SWITCH)), addresses, restart: true, fresh: false, force: false });
  }

  requestCloseGroup(cx) {
    cx.stop_propagation();
    const group = props().group;
    closeOverlay(props().overlay);
    openOverlay({
      mod: "cswap-agents", kind: "dialog", width: 440, height: 220,
      props: { agentAddress: this.menuAddress(), group, confirmClose: true },
    });
  }

  groupMenu(t) {
    const group = props().group;
    const infos = this.groupInfo;
    const known = (infos ?? []).filter(i => !i.error);
    const kinds = new Set(known.map(i => i.agent));
    const names = new Set(known.map(i => i.name));
    // One list of accounts fits only agents of one kind.
    const can = known.length > 0 && kinds.size === 1;
    const account = !infos ? "\u2026"
      : !known.length ? "no cswap account"
      : kinds.size > 1 ? "different agents"
      : names.size === 1 ? [...names][0] : `${names.size} accounts`;
    const clear = () => { setShared(CLEAR, Date.now()); closeOverlay(props().overlay); };
    // Only an idle agent whose conversation cswap can find is restarted.
    const ready = restartable(infos);
    const restartNote = !infos ? "\u2026" : !ready.length ? "none can now" : ready.length < group.length ? `${ready.length} of ${group.length}` : "";
    const actions = [cx => { if (can) this.openGroupAccountMenu(cx); }, cx => { if (ready.length) this.requestRestartGroup(cx); }, cx => this.requestCloseGroup(cx), clear];
    const item = (id, label, index, note, enabled = true) => h_flex()
      .id(id).h(31).px(8).gap(8).rounded(4).items_center()
      .text_color(enabled ? t.foreground : t.dim)
      .when(enabled, el => el.cursor_pointer().hover(s => s.bg(t.hover)).on_click((_e, cx) => actions[index](cx)))
      .when(this.menuIndex === index && enabled, el => el.bg(t.hover))
      .child(div().flex_1().child(label))
      .when(Boolean(note), el => el.child(div().max_w(130).truncate().text_size(11).text_color(t.dim).child(note)));
    return v_flex()
      .id("agent-group-menu")
      .track_focus(this.menuHandle)
      .w_full().p(4).bg(t.popover).text_size(12.8)
      .on_key_down((e, cx) => {
        if (e.key === "down") this.menuIndex = (this.menuIndex + 1) % 4;
        else if (e.key === "up") this.menuIndex = this.menuIndex <= 0 ? 3 : this.menuIndex - 1;
        else if (e.key === "enter" || e.key === "space") actions[this.menuIndex]?.(cx);
        else if (e.key === "escape") closeOverlay(props().overlay);
        else return;
        cx.stop_propagation();
        cx.notify();
      })
      .child(div().h(28).px(8).flex().items_center().text_size(11).text_color(t.dim).child(`${group.length} agents selected`))
      .child(item("group-switch-account", "Switch account", 0, account, can))
      .child(item("group-restart", `Restart ${group.length} agents`, 1, restartNote, ready.length > 0))
      .child(item("group-close", `Close ${group.length} agents\u2026`, 2, ""))
      .child(div().mx(4).my(4).h(1).bg(t.border))
      .child(item("group-clear", "Clear selection", 3, ""));
  }

  toggleAccounts(cx) {
    this.showAccounts = !this.showAccounts;
    if (this.showAccounts) this.loadAccounts(cx);
    cx.notify();
  }

  // Which account every agent runs on, from `cswap herdr ls`. It reads this
  // machine's processes and what cswap has stored; nothing is fetched. The
  // same answer says which agents sleep, checked against their processes.
  loadAccounts(cx) {
    if (this.lsBusy) return;
    this.lsBusy = true;
    const asked = Date.now();
    cx.spawn(async cx => {
      try {
        const r = await cswap(["herdr", "ls", "--json"], 30000, cx, { owner: this });
        if (r.code === 0) {
          const rows = JSON.parse(r.stdout);
          this.lsAsleep = new Map(rows.filter(a => a.asleep).map(a => [a.terminal, a]));
          this.lsAt = asked;
          this.accountOf = new Map(rows.map(a => [a.terminal, a.name]));
          // One width for the column: the longest name (about 6.3px a letter at 11px), at most 96px.
          const longest = Math.max(1, ...[...this.accountOf.values()].map(n => String(n ?? "").length));
          this.accountWidth = Math.min(96, Math.max(24, Math.ceil(longest * 6.3) + 4));
        }
        this.accountsError = r.code === 0 ? null : complaint(r);
      } catch { this.accountsError = "cswap not found"; }
      this.lsBusy = false;
      cx.notify();
    });
  }

  // An agent's account, in a column of one width on every row, where the time is otherwise.
  // Like the time, it gives way before the name does (see timeColumn).
  accountLabel(t, address) {
    const name = this.accountOf.get(address);
    return div().w(this.accountWidth ?? 48).min_w(0).flex_shrink(COLUMN_SHRINK).truncate().text_right().text_size(11).text_color(name ? t.muted : t.dim).child(name ?? "\u2013");
  }

  // The time column, 26px on every row. When the row is too narrow, it and
  // the account give way first (COLUMN_SHRINK), then the name, which keeps
  // NAME_BASIS px until they are gone; the status pill never does.
  timeColumn() {
    return h_flex().w(26).min_w(0).flex_shrink(COLUMN_SHRINK).overflow_x_hidden().items_center().justify_end();
  }

  // The status column: 14px on every row and in every view, so a change of
  // state never moves the text beside it. A selected row shows its check here.
  // An agent that needs input shows the "Needs you" pill: on that row the
  // column grows to the left, so its right edge, and the other rows' marks
  // and times, stay where they are. The pill never shrinks; the name gives way.
  statusCell(t, status, picked = false) {
    if (status === "blocked" && !picked) return this.status(t, { status });
    return h_flex().w(14).flex_none().items_center().justify_center()
      .child(picked ? svg("mods/workspace-chrome/check.svg").size(13).text_color(t.foreground) : this.status(t, { status }, true));
  }

  // The + menu's choices, started under this agent instead of in a new tab.
  requestSubAgent(cx) {
    cx.stop_propagation();
    const address = this.menuAddress();
    closeOverlay(props().overlay);
    openOverlay({ mod: "cswap-new-menu", kind: "popup", width: 300, height: 512, props: { parent: address } });
  }

  // Take a shared job once (by id) in render, clearing it and running the
  // work inside cx.spawn so render itself never calls setShared, run or exec.
  // A job that changes things (`once`, the default) runs only in the copy
  // that clears it: two copies of the list (two windows) would otherwise
  // both switch the same agent. If that copy closes before its task starts,
  // the job is still there and another copy takes it. A job every window
  // should follow (scrolling to a space) runs in each. A job left more than
  // 10 s is dropped, and `stale` says so.
  // With `traced`, each step goes in the trace under that name. A handler
  // that throws is traced, and `failed` says so to the person.
  takeJob(key, seenProp, cx, handler, { stale = null, once = true, traced = null, failed = null } = {}) {
    const job = shared(key);
    if (!job?.id || job.id === this[seenProp]) return;
    this[seenProp] = job.id;
    if (traced) trace(`${traced}.seen`, { id: job.id, age: Date.now() - job.id });
    cx.spawn(async (cx) => {
      const mine = shared(key)?.id === job.id;
      if (traced) trace(`${traced}.take`, { id: job.id, mine, age: Date.now() - job.id });
      if (mine) setShared(key, null);
      else if (once) return;
      // render calls takeJob, and spawn runs its body at once, inside that
      // render. A handler that asks for a redraw there throws ("cx.notify()
      // is not allowed during the render phase"), so leave render first.
      await cx.sleep(1);
      if (Date.now() - job.id > 10000) {
        if (traced) trace(`${traced}.stale`, { id: job.id, mine });
        if (mine) stale?.(job);
        return;
      }
      try {
        await handler(job, cx);
      } catch (e) {
        if (traced) trace(`${traced}.error`, { id: job.id, err: firstLine(e?.message ?? e, 400), at: firstLine(String(e?.stack ?? "").trim(), 400) });
        failed?.(job, e);
      }
    });
  }

  // The list's side of a new sub-agent: start it under its parent, show it,
  // and tell the parent, which is how an agent learns about a helper it did
  // not start itself.
  takeSpawn(cx) {
    this.takeJob(SPAWN, "lastSpawnId", cx, async (job, cx) => {
      if (!job?.parent) return;
      try {
        const cwd = terminals().find(k => k.address === job.parent)?.cwd ?? home();
        let argv = job.argv ?? [];
        let keep = [];
        if (argv.length) {
          // As the + menu starts an agent: in the person's shell, which stays when the agent ends.
          // Read once: the person's shell does not change while herdr runs.
          this.shell ??= (await ownCall(cx, () => exec("sh", ["-c", 'printf %s "$SHELL"']), this)).stdout.trim();
          const shell = this.shell;
          if (/\/(zsh|bash)$/.test(shell)) argv = [shell, "-ic", '"$@"; exec "$0" -i', shell, ...argv];
          else keep = ["--keep"];
        }
        const r = await ownCall(cx, () => hc(["run", "--bg", "--json", "--parent", job.parent, "--cwd", cwd, ...keep, ...(argv.length ? ["--", ...argv] : [])]), this);
        if (r.code !== 0) throw new Error(r.stderr || "hc run failed");
        const child = JSON.parse(r.stdout).address;
        run("terminal.peek", { terminal: child });
        const note = `[herdr] The user started a sub-agent under you: ${job.label} in terminal ${child}. It has no task yet. Give it one with hc send ${child} "<task>", read it with hc read ${child}, wait for it with hc wait ${child}.`;
        const told = await ownCall(cx, () => hc(["send", job.parent, note]), this);
        if (told.code !== 0) notify({ title: `${job.parent} was not told about ${child}`, body: told.stderr.trim(), level: "warning" });
      } catch (error) {
        notify({ title: `Could not start ${job.label} under ${job.parent}`, body: String(error?.message ?? error), level: "error" });
      }
      cx.notify();
    });
  }

  // The account in use and the ones on offer, from `cswap herdr info`.
  loadAccount(cx) {
    const address = this.menuAddress();
    // cswap sees this machine's agents only.
    if (machineOf(address)) { this.accountError = "other machine"; return; }
    cx.spawn(async cx => {
      try {
        const r = await cswap(["herdr", "info", address, "--json"]);
        if (r.code === 0) this.account = JSON.parse(r.stdout);
        else this.accountError = "no cswap account";
      } catch { this.accountError = "cswap not found"; }
      trace("menu.info", { addr: address, account: this.account?.account, why_not: this.account?.why_not, kids: working(this.account).length || null, error: this.accountError });
      cx.notify();
    });
  }

  // The list of accounts, as a second menu where the first one was.
  openAccountMenu(cx) {
    cx.stop_propagation();
    const info = this.account;
    if (!info) return;
    closeOverlay(props().overlay);
    openOverlay({
      mod: "cswap-agents", kind: "popup", width: 320,
      height: 44 + info.accounts.length * 31 + (info.why_not ? 46 : 0),
      props: { agentAddress: this.menuAddress(), accounts: info },
    });
  }

  // Hand the switch to the list.
  requestSwitch(acc, cx) {
    cx.stop_propagation();
    const info = props().accounts;
    const address = this.menuAddress();
    closeOverlay(props().overlay);
    if (props().infos) {
      // Only the agents that can move and are not there already.
      const { addresses, why } = selectionSwitch(props().infos, acc.key);
      if (!addresses.length) {
        trace("switch.none", { to: acc.key, from: "selection", why });
        return;
      }
      const id = nextId(shared(SWITCH));
      trace("switch.ask", { id, addrs: addresses.join(","), to: acc.key, from: "selection" });
      setShared(SWITCH, { id, addresses, key: acc.key, name: acc.name, fresh: false, force: false });
      return;
    }
    this.askOrGo(info, { addresses: [address], key: acc.key, name: acc.name });
  }

  // Hand a switch or a restart of one agent to the list, after asking when
  // it would cost something: a conversation cswap cannot find is not carried
  // over, and sub-agents at work can lose a report.
  askOrGo(info, job) {
    const fresh = info.conversation === "unknown";
    const force = working(info).length > 0;
    if (!fresh && !force) {
      const id = nextId(shared(SWITCH));
      trace(job.restart ? "restart.ask" : "switch.ask", { id, addrs: job.addresses.join(","), to: job.key });
      setShared(SWITCH, { id, ...job, fresh: false, force: false });
      return;
    }
    trace(job.restart ? "restart.dialog" : "switch.dialog", { addrs: job.addresses.join(","), to: job.key, fresh, force });
    openOverlay({
      mod: "cswap-agents", kind: "dialog", width: 460, height: fresh && force ? 290 : force ? 230 : 210,
      props: { agentAddress: info.terminal, accounts: info, confirmSwitch: { ...job, fresh, force } },
    });
  }

  // Hand the restart to the list.
  requestRestart(cx) {
    cx.stop_propagation();
    const info = this.account;
    if (!info || info.why_not || info.asleep) return;
    const address = this.menuAddress();
    closeOverlay(props().overlay);
    this.askOrGo(info, { addresses: [address], restart: true, name: info.name });
  }

  accountMenu(t) {
    const info = props().accounts;
    const rows = info.accounts;
    // For a selection: who is on each account, and who cannot move at all.
    const infos = props().infos;
    const here = (acc) => (infos ?? []).filter(i => !i.error && i.account === acc.key).length;
    const all = (acc) => infos ? here(acc) === infos.length : acc.current;
    const can = (acc) => infos
      ? acc.signed_in && infos.some(i => !stays(i) && i.account !== acc.key)
      : !info.why_not && !acc.current && acc.signed_in;
    const note = (acc) => !acc.signed_in ? "not signed in"
      : !infos ? (acc.current ? "in use" : acc.usage)
      : here(acc) ? `${here(acc)} of ${infos.length} here` : acc.usage;
    const item = (acc, index) => h_flex()
      .id(`account-${acc.key}`)
      .h(31).px(8).gap(8).rounded(4).items_center()
      .text_color(can(acc) || all(acc) ? t.foreground : t.dim)
      .when(can(acc), el => el.cursor_pointer().hover(s => s.bg(t.hover)).on_click((_e, cx) => this.requestSwitch(acc, cx)))
      .when(!can(acc), el => el.on_click(() => trace("menu.refused", { addr: info.terminal, to: acc.key, why: !acc.signed_in ? "not signed in" : acc.current ? "in use" : info.why_not ?? "cannot move" })))
      .when(this.menuIndex === index && can(acc), el => el.bg(t.hover))
      .child(h_flex().w(14).flex_none().items_center().justify_center()
        .when(all(acc), el => el.child(svg("mods/workspace-chrome/check.svg").size(13).text_color(t.foreground))))
      .child(div().flex_none().max_w(130).truncate().when(all(acc), el => el.font_semibold()).child(acc.name))
      .child(div().flex_1().min_w(0).truncate().text_right().text_size(11).text_color(t.dim).child(note(acc)));
    return v_flex()
      .id("agent-account-menu")
      .track_focus(this.menuHandle)
      .w_full().p(4).bg(t.popover).text_size(12.8)
      .on_key_down((e, cx) => {
        if (e.key === "down") this.menuIndex = (this.menuIndex + 1) % rows.length;
        else if (e.key === "up") this.menuIndex = this.menuIndex <= 0 ? rows.length - 1 : this.menuIndex - 1;
        else if (e.key === "enter" || e.key === "space") {
          const acc = rows[this.menuIndex];
          if (acc && can(acc)) this.requestSwitch(acc, cx);
        }
        else if (e.key === "escape") closeOverlay(props().overlay);
        else return;
        cx.stop_propagation();
        cx.notify();
      })
      .child(h_flex().h(28).px(8).gap(8).items_center().text_size(11).text_color(t.dim)
        .child(div().flex_1().truncate().child(`${info.agent_name} account`))
        .child(div().flex_none().child(infos ? `${infos.length} agents` : info.terminal)))
      .children(rows.map(item))
      .when(Boolean(infos), el => el.child(v_flex().pt(6).pb(4)
        .children(infos.filter(stays).map(i => div().px(8).h(19).truncate().text_size(11.5).text_color(t.muted).child(`${i.terminal} stays: ${stays(i)}`)))))
      .when(!infos && Boolean(info.why_not), el => el.child(div().px(8).pt(6).pb(4).text_size(11.5).text_color(t.muted).child(info.why_not)));
  }

  switchConfirmation(t) {
    const info = props().accounts;
    const to = props().confirmSwitch;
    const cancel = () => {
      trace("switch.cancel", { addrs: to.addresses.join(","), to: to.key });
      closeOverlay(props().overlay);
    };
    // Close first, then hand the job over, as the account popup does: the
    // list's work must not start while this dialog still gets calls.
    const go = () => {
      const id = nextId(shared(SWITCH));
      trace(to.restart ? "restart.ask" : "switch.ask", { id, addrs: to.addresses.join(","), to: to.key, from: "dialog" });
      closeOverlay(props().overlay);
      setShared(SWITCH, { ...to, id });
    };
    const kids = working(info);
    const title = to.force
      ? (to.restart ? `Restart ${info.terminal} while its sub-agents work?` : `Move ${info.terminal} while its sub-agents work?`)
      : (to.restart ? `Restart ${info.terminal} with a new conversation?` : `Start a new conversation on ${to.name}?`);
    const reasons = [];
    if (to.force) reasons.push(`${kids.length === 1 ? "A sub-agent is" : `${kids.length} sub-agents are`} still working under it: ${kids.join(", ")}. They report to ${info.terminal} when they are done, and a report that arrives while it is stopped is typed into its shell and lost. Wait for them, or go ahead and check on them afterwards.`);
    if (to.fresh) reasons.push(`cswap cannot find the conversation ${info.terminal} is in, so it cannot carry it over. ${info.agent_name} would ${to.restart ? "start again" : "start"} on ${to.name} with a new one; the old one stays in its history.`);
    const yes = to.force
      ? (to.restart ? "Restart anyway" : "Switch anyway")
      : (to.restart ? "Restart, new conversation" : "Switch, new conversation");
    const button = (id, label, index, action) => h_flex()
      .id(id).h(32).px(14).items_center().rounded(5)
      .border_1().border_color(this.confirmIndex === index ? t.foreground : t.input)
      .bg(t.popover).text_color(t.foreground).cursor_pointer()
      .hover(s => s.bg(t.hover))
      .on_click(() => action())
      .child(label);
    return v_flex()
      .id("switch-account-confirmation")
      .track_focus(this.menuHandle)
      .size_full().min_h(0).p(18).gap(12)
      .bg(t.popover).text_size(13)
      .on_key_down((e, cx) => {
        if (e.key === "escape") cancel();
        else if (e.key === "tab" || e.key === "left" || e.key === "right") this.confirmIndex = 1 - this.confirmIndex;
        else if (e.key === "enter" || e.key === "space") {
          if (this.confirmIndex === 1) go();
          else cancel();
        } else return;
        cx.stop_propagation();
        cx.notify();
      })
      .child(div().font_semibold().text_size(15).text_color(t.foreground).child(title))
      .children(reasons.map(text => div().text_color(t.muted).child(text)))
      .child(div().flex_1())
      .child(h_flex().justify_end().gap(8)
        .child(button("cancel-switch-account", "Cancel", 0, cancel))
        .child(button("confirm-switch-account", yes, 1, go)));
  }

  // Move or restart one agent and say how it went.
  async move(address, job, cx, run) {
    const failed = job.restart ? `${address} was not restarted` : `${address} was not moved`;
    try {
      const what = job.restart ? ["restart", address] : ["switch", address, job.key];
      const args = ["herdr", ...what, "--json", ...(job.fresh ? ["--fresh"] : []), ...(job.force ? ["--force"] : [])];
      // A send waits for a draft someone left in the terminal, so give it time.
      const r = await cswap(args, SWITCH_MS, cx, { owner: this, run });
      if (r.code !== 0) return { ok: false, title: failed, body: complaint(r), level: "error" };
      const done = JSON.parse(r.stdout);
      const on = job.restart ? done.account : done.to;
      // Claude's account guard: it copies the conversation to the account it runs on.
      const talk = done.copied ? "Same conversation, which Claude copied to this account." : done.resumed ? "Same conversation." : "New conversation.";
      if (done.started) return { ok: true, title: job.restart ? `${address} restarted on ${on}` : `${address} is on ${on}`, body: talk, level: "success" };
      return { ok: false, title: `${address}: started on ${on}?`, body: done.note ? `${done.note}.` : "The launch was typed, but the agent is not seen running yet. Look at the terminal.", level: "warning" };
    } catch (error) {
      return { ok: false, title: failed, body: String(error), level: "error" };
    }
  }

  // The list's side of a switch or a restart: run cswap and say how it went.
  // A selection goes one agent after the other, so no two are stopped at the
  // same time. Every row settles: when its run ends, however it ends, or at
  // its deadline if no answer ever comes (settleLate).
  takeSwitch(cx) {
    this.takeJob(SWITCH, "lastSwitchId", cx, async (job, cx) => {
      if (!job?.addresses?.length) return;
      // An agent at work already is not switched again until it is done.
      const before = busyRows();
      const busy = job.addresses.filter((a) => before[a]);
      if (busy.length) {
        notify({
          title: busy.length === 1 ? `${busy[0]} is busy` : `${busy.length} agents are busy`,
          body: `${busy.map((a) => `${a} is ${before[a].word.replace(/\u2026$/, "")}`).join(", ")}. Try again once that is done.`,
          level: "warning",
        });
      }
      const addresses = job.addresses.filter((a) => !before[a]);
      if (!addresses.length) return;
      const many = addresses.length > 1;
      if (many) this.selected.clear();
      const word = job.restart ? "restarting\u2026" : "switching\u2026";
      const what = job.restart ? { kind: "restart" } : { kind: "switch", key: job.key, name: job.name };
      // One after the other: each row's deadline allows for the ones before it.
      const now = Date.now();
      const runs = new Map(addresses.map((a) => [a, newRun(now)]));
      let rows = before;
      addresses.forEach((a, i) => {
        rows = busyStart(rows, a, word, probeRoom() + (i + 1) * SWITCH_MS + BUSY_MARGIN_MS, now, runs.get(a), what);
      });
      setShared(BUSY, rows);
      for (const a of addresses) trace("busy.start", { addr: a, run: runs.get(a), word, until: rows[a]?.until - now });
      const end = (a) => {
        const next = busyEnd(busyRows(), a, runs.get(a));
        if (next) { setShared(BUSY, next); trace("busy.end", { addr: a, run: runs.get(a) }); }
      };
      // Inside the try: whatever fails from here, the finally frees the rows.
      try {
        cx.notify();
        const start = job.restart
          ? (many ? `Restarting ${addresses.length} agents\u2026` : `Restarting ${addresses[0]}\u2026`)
          : (many ? `Moving ${addresses.length} agents to ${job.name}\u2026` : `Moving ${addresses[0]} to ${job.name}\u2026`);
        notify({ title: start, level: "info", timeout: 5000 });
        let moved = 0;
        for (const address of addresses) {
          try {
            const how = await this.move(address, job, cx, runs.get(address));
            trace("switch.done", { addr: address, run: runs.get(address), ok: how.ok, title: how.title, body: how.ok ? null : how.body });
            if (how.ok) moved += 1;
            // One line each for a single agent or a failure; a group gets one summary.
            if (!many || !how.ok) notify({ title: how.title, body: how.body, level: how.level });
          } finally {
            end(address);
            cx.notify();
          }
        }
        const sum = job.restart ? `${moved} of ${addresses.length} agents restarted` : `${moved} of ${addresses.length} agents are on ${job.name}`;
        if (many) notify({ title: sum, body: "Each kept its conversation.", level: moved === addresses.length ? "success" : "warning" });
        if (this.showAccounts) this.loadAccounts(cx);
      } finally {
        for (const a of addresses) end(a);
        cx.notify();
      }
    }, {
      traced: "switch",
      stale: (job) => notify({
        title: job.restart ? "Nothing was restarted" : "Nothing was moved",
        body: "The list took the request too late (after 10 s). Try again.",
        level: "warning",
      }),
      failed: (job, e) => notify({
        title: job.restart ? "The restart failed" : "The switch failed",
        body: `${firstLine(e?.message ?? e)}. The trace has more: cswap herdr trace.`,
        level: "error",
      }),
    });
  }

  // Rows whose answer never came: off at their deadline, then cswap is asked
  // where the agent runs now, and that is what the toast says. Any copy of
  // the list may do it; the one that takes the rows off says it.
  settleLate(cx) {
    const now = Date.now();
    if (!Object.values(busyRows()).some((r) => !(now < r?.until))) return;
    cx.spawn(async (cx) => {
      await cx.sleep(1); // out of render first: cx.notify() throws there
      const { rows, late, changed } = busyOverdue(busyRows(), Date.now());
      if (!changed) return;
      setShared(BUSY, rows);
      for (const row of late) {
        let info = null;
        if (row.what?.kind === "switch") {
          try {
            const r = await cswap(["herdr", "info", row.address, "--json"], 10000, cx, { owner: this, run: row.run });
            if (r.code === 0) info = JSON.parse(r.stdout);
          } catch { info = null; }
        }
        const v = lateVerdict(row, info, Date.now());
        trace("busy.late", { addr: row.address, run: row.run, kind: row.what?.kind, said: v.title });
        notify({ title: v.title, body: v.body, level: v.level });
      }
      cx.notify();
    });
  }

  // Write the trace's waiting lines, from the list's own call.
  flushTrace(cx) {
    if (!TRACE.due()) return;
    TRACE.flush(Date.now(), (f) => ownCall(cx, f, this));
  }

  // A timer for the next deadline, so an overdue row goes even when nothing
  // else redraws the list; kept in step with the rows at every render.
  syncDeadline(cx) {
    const at = busyNext(busyRows());
    if (at === this.deadlineAt) return;
    this.deadlineTimer?.cancel();
    this.deadlineTimer = null;
    this.deadlineAt = at;
    if (at === null) return;
    this.deadlineTimer = cx.timer.after(Math.max(0, at - Date.now()) + 250, (cx) => {
      this.deadlineTimer = null;
      this.deadlineAt = undefined;
      cx.notify();
    });
  }

  menuAddress() {
    const address = props()?.agentAddress;
    if (typeof address !== "string" || !address.trim()) throw new Error("Missing agent address");
    return address;
  }

  // A top-level agent alone in its tab is renamed as its tab is: herdr asks for
  // the name, and the tab bar and this list both show it. One in a split tab, a
  // hidden agent, or a sub-agent keeps its own name in cswap.names.
  rename(cx) {
    cx.stop_propagation();
    const address = this.menuAddress();
    const all = terminals();
    const k = all.find(x => x.address === address);
    const sub = Boolean(k?.parent && all.some(p => p.address === k.parent && p.state === "live"));
    const ps = panes();
    const pane = ps.find(p => p.terminal === address);
    const tab = pane?.tab ?? agents().find(a => a.address === address)?.tab;
    const alone = tab ? ps.filter(p => p.tab === tab).length === 1 : false;
    closeOverlay(props().overlay);
    // herdr's own prompt for a lone agent's tab, when the tab holds its name
    // (or it has none), so that prompt starts from it; else the dialog does.
    const tabInfo = tab ? spaces().flatMap((s) => s.tabs).find((x) => x.id === tab) : null;
    const given = givenName({ record: recordOf(address, shared(NAMES)), label: ownerLabel(k), pane: pane?.name, tab: tabName(tabInfo, alone, programNames(pane, k)) });
    if (!sub && tab && alone && (!given || (tabInfo?.named && tabInfo.name?.trim() === given))) { run("tab.rename", { id: tab }); return; }
    openOverlay({ mod: "cswap-agents", kind: "dialog", width: 420, height: 196,
      props: { rename: address, value: shownNameOf(address, ps, spaces(), all) ?? "" } });
  }

  // Close first, then keep the name and hand its label to the list, which
  // writes it in a call of its own (takeRename).
  saveName() {
    const address = props().rename;
    const name = this.text.trim();
    closeOverlay(props().overlay);
    // A clear keeps "" (names.js givenName), so another computer's label is hidden too.
    setShared(NAMES, { ...(shared(NAMES) ?? {}), [address]: name });
    setShared(RENAME, { id: nextId(shared(RENAME)), address, name });
  }

  // The list's side of a restore choice: the label cswap's save reads, and
  // a save soon, so a terminal ended right after still has its choice.
  // Choices for one terminal run one after another, each from the one asked
  // before it (`policyWant`, which herdr's labels may not show yet), so two
  // quick clicks never leave keep as neither wants it.
  takePolicy(cx) {
    this.takeJob(POLICY, "lastPolicyId", cx, (job, cx) => {
      if (!job?.address) return;
      const address = job.address;
      this.policyWant ??= new Map();
      this.policyChain ??= new Map();
      const prev = this.policyWant.has(address)
        ? this.policyWant.get(address)
        : restoreChoice(terminals().find((k) => k.address === address));
      this.policyWant.set(address, job.choice);
      const before = this.policyChain.get(address) ?? Promise.resolve();
      const done = before
        .then(() => this.applyPolicy(address, prev, job.choice, cx))
        .catch(() => {})
        // A moment more, for herdr's labels to show the choice to unkeepNone.
        .then(() => cx.sleep(2000))
        .catch(() => {})
        .then(() => {
          if (this.policyChain.get(address) !== done) return;
          this.policyChain.delete(address);
          this.policyWant.delete(address);
        });
      this.policyChain.set(address, done);
      this.saveSoon(cx);
    });
  }

  // Set one restore choice: its label, then herdr's keep, which brings a
  // kept terminal back by itself after a stop: "Don't restore" turns it off,
  // and leaving that choice turns it on again. Another computer's terminal
  // is not saved here, so its keep is left alone.
  async applyPolicy(address, prev, choice, cx) {
    const ok = await setLabels(address, [restoreLabel(choice)], cx, this);
    if (!ok) {
      notify({ title: "The restore choice was not saved", body: `herdr did not take the label on ${address}.`, level: "error" });
      return;
    }
    const words = machineOf(address) ? null : keepFor(prev, choice);
    if (!words || checking()) return;
    const r = await ownCall(cx, () => hc([...words, address]), this).catch(() => null);
    if (r?.code === 0) return;
    const body = choice === "none"
      ? `herdr still keeps ${address}, so it comes back after a restart.`
      : `herdr does not keep ${address}, so it will not come back after a restart.`;
    notify({ title: "The restore choice is only half set", body, level: "error" });
  }

  // One name for each terminal with a pane, in every place it lives
  // (names.js settleName): this computer's record and the terminal's label,
  // its tab when it is alone in it, and its pane. A rename or a clear in
  // one (the Rename dialog, a tab rename, herdr's pane Rename in the header)
  // goes to the others; a change nobody made writes nothing. Another
  // computer's terminal waits while its machine's layout is not ready. All
  // records go in one setShared; labels and renames run after the draw.
  syncNames(ps, sp, all, cx) {
    if (checking()) return;
    const names = shared(NAMES) ?? {};
    const ready = new Set(machines().filter((m) => m.name && m.layout === "ready").map((m) => m.name));
    const live = new Map(all.filter((k) => k.state === "live").map((k) => [k.address, k]));
    const shown = ps.filter((p) => p.terminal && live.has(p.terminal));
    // Nothing it reads changed: nothing to do.
    const key = JSON.stringify([
      [...ready], [...this.asleep.keys()],
      ps.map((p) => [p.pane, p.terminal, p.tab, p.name, p.program?.name]),
      sp.flatMap((s) => s.tabs.map((tb) => [tb.id, tb.named, tb.name])),
      shown.map((p) => { const k = live.get(p.terminal); return [k.address, k.name, k.program?.name, k.status, k.labels, names[k.address]]; }),
    ]);
    if (key === this.nameKey) return;
    this.nameKey = key;
    this.nameSeen ??= new Map();
    this.nameWrote ??= new Map();
    const now = Date.now();
    prunePendingNames(all, now);
    const tabs = new Map(sp.flatMap((s) => s.tabs.map((tb) => [tb.id, tb])));
    const inTab = new Map();
    for (const p of ps) inTab.set(p.tab, (inTab.get(p.tab) ?? 0) + 1);
    const looked = new Set();
    const records = {};
    const jobs = [];
    for (const p of shown) {
      const k = live.get(p.terminal);
      const address = k.address;
      if (!["agent", "sleeper", "plain"].includes(kindOf(k, { asleep: this.asleep }))) continue;
      const machine = machineOf(address);
      looked.add(address);
      // Its machine's layout is not there: wait, and keep what was seen.
      if (machine && !ready.has(machine)) continue;
      const held = this.asleep.has(address) ? this.heldBy(k) : null;
      const more = held ? [held.name, held.key] : [];
      const sources = nameSources({ address, k, p, tab: tabs.get(p.tab), alone: inTab.get(p.tab) === 1, names, programs: more });
      const r = settleName(sources, this.nameSeen.get(address) ?? null, { wrote: this.nameWrote.get(address), at: now, noTab: programNames(p, k, more), remote: Boolean(machine) });
      this.nameSeen.set(address, r.seen);
      this.nameWrote.set(address, r.wrote);
      if ("record" in r.write) records[address] = r.write.record;
      if ("label" in r.write || "tab" in r.write || "pane" in r.write) jobs.push({ address, pane: p.pane, tab: p.tab, write: r.write });
    }
    for (const address of [...this.nameSeen.keys()]) {
      if (!looked.has(address)) { this.nameSeen.delete(address); this.nameWrote.delete(address); }
    }
    if (!Object.keys(records).length && !jobs.length) return;
    cx.spawn(async (cx) => {
      // The records first, in one write, so the next draw reads them.
      if (Object.keys(records).length) {
        const next = { ...(shared(NAMES) ?? {}) };
        for (const [address, name] of Object.entries(records)) {
          if (name === null) delete next[address]; else next[address] = name;
        }
        setShared(NAMES, next);
      }
      if (!jobs.length) return;
      // Out of the draw before herdr is asked anything.
      await cx.sleep(1);
      for (const { address, pane, tab, write } of jobs) {
        if ("label" in write) labelName(address, write.label, cx, this);
        if ("tab" in write) run("tab.rename", { id: tab, name: write.tab });
        if ("pane" in write) run("pane.rename", { pane, name: write.pane });
      }
    });
  }

  // The list's side of a rename: the label every computer's list reads.
  takeRename(cx) {
    this.takeJob(RENAME, "lastRenameId", cx, (job, cx) => {
      if (job?.address) labelName(job.address, job.name ?? "", cx, this);
    });
  }

  renameDialog(t) {
    const cancel = () => closeOverlay(props().overlay);
    const button = (id, label, primary, action) => h_flex().id(id).h(32).px(14).items_center().rounded(8)
      .border_1().border_color(primary ? t.solid : t.input).bg(primary ? t.solid : t.raised)
      .text_color(primary ? t.solid_foreground : t.foreground).text_size(12.5).font_medium().cursor_pointer()
      .hover(s => s.opacity(0.88)).on_click(action).child(label);
    return v_flex().id("rename-sub-agent").track_focus(this.menuHandle)
      .on_key_down((e, cx) => { if (e.key === "escape") { cancel(); cx.stop_propagation(); } })
      .w_full().min_h(0).p(18).bg(t.popover).text_color(t.foreground)
      .child(h_flex().items_center().child(div().flex_1().text_size(15).font_semibold().child(`Rename ${props().rename}`))
        .child(div().text_size(11).text_color(t.dim).child("Esc")))
      .child(div().pt(16).pb(7).text_size(11.5).text_color(t.dim).child("Name in the agents list"))
      .child(Input.new(this.input).h(36).px(10).rounded(9).border_1().border_color(t.accent).bg(t.background).text_size(12.8).text_color(t.foreground))
      .child(div().pt(6).text_size(11.5).text_color(t.dim).child("Empty: its own name again."))
      .child(div().flex_1())
      .child(h_flex().gap(8).justify_end()
        .child(button("rename-cancel", "Cancel", false, cancel))
        .child(button("rename-save", "Save", true, () => this.saveName())));
  }

  // Put the agent beside the pane you are on. Handed to the list's placement
  // runner so cross-machine checks, onlyPane checks and park/keep waits apply.
  showBeside(place, cx) {
    cx.stop_propagation();
    const address = this.menuAddress();
    const ps = panes();
    const targetId = focused()?.pane ?? ps.find((p) => p.focused)?.pane;
    const target = ps.find((p) => p.pane === targetId);
    closeOverlay(props().overlay);
    if (!target) {
      notify({ title: `Cannot place ${address}`, body: "No pane is focused to split beside.", level: "warning", timeout: 5000 });
      return;
    }
    setShared(PLACE, {
      id: nextId(shared(PLACE)),
      kind: "place",
      terminal: address,
      target: target.pane,
      beside: target.terminal,
      zone: place === "down" ? "bottom" : "right",
    });
  }

  // Hide: the pane goes (never the last pane of a space), and the list runs
  // `hc keep` for top-level agents after the park resolves.
  // Unhide: a tab in the space it was last in.
  toggleHidden(cx) {
    cx.stop_propagation();
    const address = this.menuAddress();
    const ps = panes();
    const own = ps.find((p) => p.terminal === address);
    closeOverlay(props().overlay);
    if (own) {
      if (onlyPane(own, ps)) {
        notify({ title: `${address} stays in its pane`, body: "It is the only pane in this space; hiding it would close the space.", level: "info", timeout: 5000 });
        return;
      }
      setShared(PLACE, { id: nextId(shared(PLACE)), kind: "park", terminal: address });
      return;
    }
    setShared(PLACE, { id: nextId(shared(PLACE)), kind: "tab", terminal: address });
  }

  // Open the "Open as" submenu to choose how this agent opens (side, center, full).
  openOpenAsMenu(cx) {
    cx.stop_propagation();
    const address = this.menuAddress();
    closeOverlay(props().overlay);
    openOverlay({
      mod: "cswap-agents", kind: "popup", width: 240, height: 168,
      props: { agentAddress: address, openAsMenu: true },
    });
  }

  // What a restore does with a plain terminal: its label, read at the next
  // save (src/herdr_plain.rs).
  openRestoreMenu(cx) {
    cx.stop_propagation();
    const address = this.menuAddress();
    closeOverlay(props().overlay);
    openOverlay({
      mod: "cswap-agents", kind: "popup", width: 264, height: 28 + RESTORE_CHOICES.length * 31 + 8,
      props: { agentAddress: address, restoreMenu: true },
    });
  }

  restoreMenu(t) {
    const address = this.menuAddress();
    const current = restoreChoice(terminals().find((k) => k.address === address));
    // The popup closes, and a call it started may end with it: the list
    // writes the label (takePolicy).
    const choose = (c) => {
      closeOverlay(props().overlay);
      if (c !== current) setShared(POLICY, { id: nextId(shared(POLICY)), address, choice: c });
    };
    return v_flex()
      .id("terminal-restore-menu")
      .track_focus(this.menuHandle)
      .w_full().p(4).bg(t.popover).text_size(12.8)
      .on_key_down((e, cx) => {
        if (e.key === "down") this.menuIndex = (this.menuIndex + 1) % RESTORE_CHOICES.length;
        else if (e.key === "up") this.menuIndex = this.menuIndex <= 0 ? RESTORE_CHOICES.length - 1 : this.menuIndex - 1;
        else if (e.key === "enter" || e.key === "space") {
          const c = RESTORE_CHOICES[this.menuIndex];
          if (c) choose(c.id);
        } else if (e.key === "escape") closeOverlay(props().overlay);
        else return;
        cx.stop_propagation();
        cx.notify();
      })
      .child(div().h(28).px(8).flex().items_center().text_size(11).text_color(t.dim).child(`After a restart, or reopened, ${address} comes back as`))
      .children(RESTORE_CHOICES.map((c, index) => h_flex()
        .id(`restore-${c.id}`)
        .h(31).px(8).gap(8).rounded(4).items_center()
        .text_color(t.foreground).cursor_pointer()
        .hover((st) => st.bg(t.hover))
        .when(this.menuIndex === index, (el) => el.bg(t.hover))
        .on_click((_e, cx) => { cx.stop_propagation(); choose(c.id); })
        .child(h_flex().w(14).flex_none().items_center().justify_center()
          .when(current === c.id, (el) => el.child(svg("mods/workspace-chrome/check.svg").size(13).text_color(t.foreground))))
        .child(div().flex_1().truncate().child(c.label))
        .when(Boolean(c.note), (el) => el.child(div().flex_none().text_size(11).text_color(t.dim).child(c.note)))));
  }

  openAsMenu(t) {
    const address = this.menuAddress();
    // "default" follows Settings > Look; the others pin a mode to this agent.
    const choices = ["default", ...MODES];
    const pinned = pinnedMode(address);
    const current = pinned ?? "default";
    const sub = isSubTerm(address);
    const fallback = layoutOptions()[sub ? "subagents_open_as" : "agents_open_as"];
    const setting = MODE_LABELS[MODES.includes(fallback) ? fallback : sub ? "center" : "full"];
    const labelOf = (c) => (c === "default" ? `Default \u00b7 ${setting}` : MODE_LABELS[c]);
    const choose = (c) => {
      setMode(address, c === "default" ? null : c);
      closeOverlay(props().overlay);
    };
    return v_flex()
      .id("agent-open-as-menu")
      .track_focus(this.menuHandle)
      .w_full().p(4).bg(t.popover).text_size(12.8)
      .on_key_down((e, cx) => {
        if (e.key === "down") this.menuIndex = (this.menuIndex + 1) % choices.length;
        else if (e.key === "up") this.menuIndex = this.menuIndex <= 0 ? choices.length - 1 : this.menuIndex - 1;
        else if (e.key === "enter" || e.key === "space") {
          const c = choices[this.menuIndex];
          if (c) choose(c);
        } else if (e.key === "escape") closeOverlay(props().overlay);
        else return;
        cx.stop_propagation();
        cx.notify();
      })
      .child(div().h(28).px(8).flex().items_center().text_size(11).text_color(t.dim).child(`Open ${address} as`))
      .children(choices.map((c, index) => h_flex()
        .id(`open-as-${c}`)
        .h(31).px(8).gap(8).rounded(4).items_center()
        .text_color(t.foreground).cursor_pointer()
        .hover((st) => st.bg(t.hover))
        .when(this.menuIndex === index, (el) => el.bg(t.hover))
        .on_click((_e, cx) => { cx.stop_propagation(); choose(c); })
        .child(h_flex().w(14).flex_none().items_center().justify_center()
          .when(current === c, (el) => el.child(svg("mods/workspace-chrome/check.svg").size(13).text_color(t.foreground))))
        .child(div().flex_1().truncate().child(labelOf(c)))));
  }

  copyAgentId(cx) {
    cx.stop_propagation();
    cx.write_to_clipboard(this.menuAddress());
    closeOverlay(props().overlay);
  }

  // Include kept tabs and walk through finished ancestors. Herdr's normal
  // terminal.kill deliberately spares kept descendants, so target each one.
  closingTree(address, all) {
    const byAddress = new Map(all.map(t => [t.address, t]));
    if (byAddress.get(address)?.state !== "live") throw new Error("Agent is no longer running");
    const children = new Map();
    for (const terminal of all) {
      if (!terminal.parent) continue;
      if (!children.has(terminal.parent)) children.set(terminal.parent, []);
      children.get(terminal.parent).push(terminal.address);
    }
    const visiting = new Set();
    const visited = new Set();
    const ordered = [];
    const visit = current => {
      if (visiting.has(current)) throw new Error("Cycle in agent hierarchy");
      if (visited.has(current)) return;
      visiting.add(current);
      for (const child of children.get(current) ?? []) visit(child);
      visiting.delete(current);
      visited.add(current);
      if (byAddress.get(current)?.state === "live") ordered.push(current);
    };
    visit(address);
    return ordered;
  }

  requestCloseAgentTree(cx) {
    cx.stop_propagation();
    const address = this.menuAddress();
    closeOverlay(props().overlay);
    openOverlay({
      mod: "cswap-agents", kind: "dialog", width: 440, height: 200,
      props: { agentAddress: address, confirmClose: true },
    });
  }

  closeConfirmation(t) {
    const cancel = () => closeOverlay(props().overlay);
    const button = (id, label, index, action) => h_flex()
      .id(id).h(32).px(14).items_center().rounded(5)
      .border_1().border_color(this.confirmIndex === index ? t.foreground : t.input)
      .bg(t.popover).text_color(t.foreground).cursor_pointer()
      .hover(s => s.bg(t.hover))
      .on_click((_e, cx) => action(cx))
      .child(label);
    return v_flex()
      .id("close-agent-confirmation")
      .track_focus(this.menuHandle)
      .size_full().min_h(0).p(18).gap(12)
      .bg(t.popover).text_size(13)
      .on_key_down((e, cx) => {
        if (e.key === "escape") cancel();
        else if (e.key === "tab" || e.key === "left" || e.key === "right") this.confirmIndex = 1 - this.confirmIndex;
        else if (e.key === "enter" || e.key === "space") {
          if (this.confirmIndex === 1) this.closeAgentTree(cx);
          else cancel();
        } else return;
        cx.stop_propagation();
        cx.notify();
      })
      .child(div().font_semibold().text_size(15).text_color(t.foreground).child(props().group ? `Close ${props().group.length} agents?` : "Close agent tree?"))
      .child(div().text_color(t.muted).child(props().group
        ? `Close ${props().group.join(", ")} and all child agents beneath them, including agents in separate tabs?`
        : `Close ${this.menuAddress()} and all child agents beneath it, including agents in separate tabs?`))
      .child(div().flex_1())
      .child(h_flex().justify_end().gap(8)
        .child(button("cancel-close-agent", "Cancel", 0, cancel))
        .child(button("confirm-close-agent", this.closing ? "Closing…" : props().group ? "Close them" : "Close tree", 1, cx => this.closeAgentTree(cx))));
  }

  closeAgentTree(cx) {
    cx.stop_propagation();
    if (!props()?.confirmClose) throw new Error("Closing an agent tree requires confirmation");
    if (this.closing) return;
    const address = this.menuAddress();
    this.closing = true;
    cx.notify();
    cx.spawn(async cx => {
      try {
        // The live sidebar omits finished intermediaries whose children may
        // still run. Include retained records before walking the hierarchy.
        const result = await hc(["ls", "--all", "--json"]);
        if (result.code !== 0) throw new Error(result.stderr || "Could not load agent hierarchy");
        const listedHere = JSON.parse(result.stdout).terminals;
        if (!Array.isArray(listedHere)) throw new Error("Invalid agent hierarchy response");
        // hc lists other machines' terminals too, with parents as their own
        // machine names them (`t7`), which would tie them to this computer's
        // t7. So this computer's from hc (finished ones too), another
        // computer's from herdr's view (live ones, parents qualified).
        const records = [...listedHere.filter((r) => !machineOf(r.address)), ...terminals().filter((k) => machineOf(k.address))];
        // A selection: every tree, each terminal once. One that ended meanwhile is passed over.
        const live = new Set(records.filter(r => r.state === "live").map(r => r.address));
        const roots = props().group ? props().group.filter(a => live.has(a)) : [address];
        const addresses = [...new Set(roots.flatMap(root => this.closingTree(root, records)))];
        // This computer's cswap keeps only its own closed agents.
        const here = addresses.filter((a) => !machineOf(a));
        if (here.length) {
          // Save the forget before killing the terminals, while they still
          // belong to the live tree.
          const selectors = here.map((address) => `live:${address}`);
          const result = await cswap(["herdr", "closed", "--forget", ...selectors, "--json"], 60000);
          if (result.code !== 0) throw new Error(complaint(result));
        }
        // Native commands queue the shutdown work independently of this popup.
        for (const terminal of addresses) run("terminal.kill", { terminal });
        if (props().group) setShared(CLEAR, Date.now());
        closeOverlay(props().overlay);
      } catch (error) {
        this.closing = false;
        notify({ title: "Could not close agent tree", body: String(error), level: "error" });
        cx.notify();
      }
    });
  }

  // The menu of a plain terminal: what any terminal can do. No account,
  // restart, sleep or sub-agent: those are the agent's.
  terminalMenu(t) {
    const address = this.menuAddress();
    const ps = panes();
    const here = ps.some((p) => p.terminal === address && p.focused);
    const shownNow = ps.some((p) => p.terminal === address);
    const openAsLabel = pinnedMode(address) ? MODE_LABELS[modeOf(address)] : "Default";
    const actions = {
      copy: (cx) => this.copyAgentId(cx),
      rename: (cx) => this.rename(cx),
      right: (cx) => { if (!here) this.showBeside("right", cx); },
      below: (cx) => { if (!here) this.showBeside("down", cx); },
      hide: (cx) => this.toggleHidden(cx),
      openAs: (cx) => this.openOpenAsMenu(cx),
      restore: (cx) => this.openRestoreMenu(cx),
      end: (cx) => this.requestEnd(cx),
      unpin: () => {
        const pins = pinsHere();
        if (pins[address] != null) setShared(PINS, togglePin(pins, address));
        closeOverlay(props().overlay);
      },
    };
    const notes = {
      copy: address, right: here ? "shown here" : "", below: here ? "shown here" : "",
      hide: shownNow ? "keeps running" : "", openAs: openAsLabel,
      restore: RESTORE_CHOICES.find((c) => c.id === restoreChoice(terminals().find((k) => k.address === address)))?.short,
    };
    const labels = { hide: shownNow ? "Hide" : "Unhide" };
    const items = terminalItems({ canUnpin: Boolean(props().canUnpin), local: !machineOf(address) });
    const enabled = (it) => !((it.id === "right" || it.id === "below") && here);
    const last = items.length - 1;
    const pick = (i, cx) => { const it = items[i]; if (it && enabled(it)) actions[it.id](cx); };
    let el = v_flex()
      .id("terminal-context-menu")
      .track_focus(this.menuHandle)
      .w_full()
      .p(4)
      .bg(t.popover)
      .text_size(12.8)
      .on_key_down((e, cx) => {
        if (e.key === "down") this.menuIndex = (this.menuIndex + 1) % (last + 1);
        else if (e.key === "up") this.menuIndex = this.menuIndex <= 0 ? last : this.menuIndex - 1;
        else if (e.key === "enter" || e.key === "space") pick(this.menuIndex, cx);
        else if (e.key === "escape") closeOverlay(props().overlay);
        else return;
        cx.stop_propagation();
        cx.notify();
      });
    items.forEach((it, i) => {
      if (it.gap) el = el.child(div().mx(4).my(4).h(1).bg(t.border));
      const on = enabled(it);
      el = el.child(h_flex()
        .id(`terminal-${it.id}`)
        .h(31).px(8).gap(8).rounded(4).items_center()
        .text_color(on ? t.foreground : t.dim)
        .when(on, (x) => x.cursor_pointer().hover((s) => s.bg(t.hover)).on_click((_e, cx) => actions[it.id](cx)))
        .when(this.menuIndex === i && on, (x) => x.bg(t.hover))
        .child(div().flex_1().child(labels[it.id] ?? it.label))
        .when(Boolean(notes[it.id]), (x) => x.child(div().max_w(120).truncate().text_size(11).text_color(t.dim).child(notes[it.id]))));
    });
    return el;
  }

  // End a plain terminal. A shell at its prompt ends at once; anything else in
  // front (a server, an editor, leaf) is asked about first.
  requestEnd(cx) {
    cx.stop_propagation();
    const address = this.menuAddress();
    closeOverlay(props().overlay);
    const all = terminals();
    const k = all.find((x) => x.address === address);
    if (!k || k.state !== "live") return;
    // What herdr's kill would end with it: terminals started from it.
    const paned = new Set(panes().map((p) => p.terminal).filter(Boolean));
    const ps = panes();
    const sp = spaces();
    const ending = endsWith(address, all, paned).map((x) => shownNameOf(x.address, ps, sp, all) || x.program?.name || x.address);
    if (!endAsks(k, ending)) { run("terminal.kill", { terminal: address }); return; }
    openOverlay({
      mod: "cswap-agents", kind: "dialog", width: 440, height: ending.length ? 210 : 180,
      props: { agentAddress: address, confirmEnd: true, running: k.program?.shell ? null : k.program?.name || k.title || "a program", ending },
    });
  }

  endConfirmation(t) {
    const address = this.menuAddress();
    const cancel = () => closeOverlay(props().overlay);
    const end = () => { run("terminal.kill", { terminal: address }); closeOverlay(props().overlay); };
    const button = (id, label, index, action) => h_flex()
      .id(id).h(32).px(14).items_center().rounded(5)
      .border_1().border_color(this.confirmIndex === index ? t.foreground : t.input)
      .bg(t.popover).text_color(t.foreground).cursor_pointer()
      .hover(s => s.bg(t.hover))
      .on_click(() => action())
      .child(label);
    return v_flex()
      .id("end-terminal-confirmation")
      .track_focus(this.menuHandle)
      .size_full().min_h(0).p(18).gap(12)
      .bg(t.popover).text_size(13)
      .on_key_down((e, cx) => {
        if (e.key === "escape") cancel();
        else if (e.key === "tab" || e.key === "left" || e.key === "right") this.confirmIndex = 1 - this.confirmIndex;
        else if (e.key === "enter" || e.key === "space") (this.confirmIndex === 1 ? end : cancel)();
        else return;
        cx.stop_propagation();
        cx.notify();
      })
      .child(div().font_semibold().text_size(15).text_color(t.foreground).child("End terminal?"))
      .child(div().text_color(t.muted).child(endText(address, props().running, props().ending ?? [])))
      .child(div().flex_1())
      .child(h_flex().justify_end().gap(8)
        .child(button("cancel-end-terminal", "Cancel", 0, cancel))
        .child(button("confirm-end-terminal", "End terminal", 1, end)));
  }

  agentMenu(t) {
    const item = (id, label, index, action, address, enabled = true) => h_flex()
      .id(id)
      .h(31)
      .px(8)
      .gap(8)
      .rounded(4)
      .items_center()
      .text_color(enabled ? t.foreground : t.dim)
      .when(enabled, el => el.cursor_pointer().hover(s => s.bg(t.hover)).on_click((_e, cx) => action(cx)))
      .when(this.menuIndex === index && enabled, el => el.bg(t.hover))
      .child(div().flex_1().child(label))
      .when(Boolean(address), el => el.child(div().max_w(120).truncate().text_size(11).text_color(t.dim).child(address)));
    // A sub-agent is started through this machine's hc.
    const local = !machineOf(this.menuAddress());
    // The account in use sits beside the item that changes it.
    const account = this.account ? this.account.name : this.accountError ?? "\u2026";
    // Stop it and start it again where it is: how an update takes hold.
    const canRestart = Boolean(this.account) && !this.account.why_not && !this.account.asleep;
    const below = working(this.account).length;
    // Beside the pane you are on: not the one it is in already.
    const ps = panes();
    const here = ps.some(p => p.terminal === this.menuAddress() && p.focused);
    const shownNow = ps.some(p => p.terminal === this.menuAddress());
    const openAsLabel = pinnedMode(this.menuAddress()) ? MODE_LABELS[modeOf(this.menuAddress())] : "Default";
    const restartNote = !this.account ? (this.accountError ?? "\u2026") : this.account.asleep ? "asleep" : this.account.why_not ? "in a turn" : below ? `${below} working below` : "";
    // Sleep or Wake, beside Restart agent.
    const asleep = Boolean(props().asleep);
    const sleepNote = asleep ? "" : this.sleepNote();
    const canSleep = asleep || (Boolean(this.account) && !sleepNote);
    const sleepAction = cx => { if (canSleep) this.requestSleep(asleep, cx); };
    const canUnpin = Boolean(props().canUnpin);
    const last = canUnpin ? 11 : 10;
    const unpin = () => {
      const address = this.menuAddress();
      const pins = pinsHere();
      if (pins[address] != null) setShared(PINS, togglePin(pins, address));
      closeOverlay(props().overlay);
    };
    return v_flex()
      .id("agent-context-menu")
      .track_focus(this.menuHandle)
      .w_full()
      .p(4)
      .bg(t.popover)
      .text_size(12.8)
      .on_key_down((e, cx) => {
        if (e.key === "down") this.menuIndex = (this.menuIndex + 1) % (last + 1);
        else if (e.key === "up") this.menuIndex = this.menuIndex <= 0 ? last : this.menuIndex - 1;
        else if (e.key === "enter" || e.key === "space") {
          if (this.menuIndex === 11) unpin();
          else if (this.menuIndex === 10) this.requestCloseAgentTree(cx);
          else if (this.menuIndex === 9) sleepAction(cx);
          else if (this.menuIndex === 8) this.requestRestart(cx);
          else if (this.menuIndex === 7) this.openOpenAsMenu(cx);
          else if (this.menuIndex === 6) this.toggleHidden(cx);
          else if (this.menuIndex === 5) { if (!here) this.showBeside("down", cx); }
          else if (this.menuIndex === 4) { if (!here) this.showBeside("right", cx); }
          else if (this.menuIndex === 3) { if (local) this.requestSubAgent(cx); }
          else if (this.menuIndex === 2) this.openAccountMenu(cx);
          else if (this.menuIndex === 1) this.rename(cx);
          else if (this.menuIndex === 0) this.copyAgentId(cx);
        }
        else if (e.key === "escape") closeOverlay(props().overlay);
        else return;
        cx.stop_propagation();
        cx.notify();
      })
      .child(item("copy-agent-id", "Copy agent ID", 0, cx => this.copyAgentId(cx), this.menuAddress()))
      .child(item("rename-agent", "Rename\u2026", 1, cx => this.rename(cx), ""))
      .child(item("switch-account", "Switch account", 2, cx => this.openAccountMenu(cx), account, Boolean(this.account)))
      .child(item("add-sub-agent", "Add sub-agent\u2026", 3, cx => this.requestSubAgent(cx), local ? "" : "other machine", local))
      .child(div().mx(4).my(4).h(1).bg(t.border))
      .child(item("show-right", "Show on the right", 4, cx => this.showBeside("right", cx), here ? "shown here" : "", !here))
      .child(item("show-below", "Show below", 5, cx => this.showBeside("down", cx), here ? "shown here" : "", !here))
      .child(item("hide-agent", shownNow ? "Hide" : "Unhide", 6, cx => this.toggleHidden(cx), shownNow ? "keeps running" : ""))
      .child(item("open-as", "Open as", 7, cx => this.openOpenAsMenu(cx), openAsLabel))
      .child(div().mx(4).my(4).h(1).bg(t.border))
      .child(item("restart-agent", "Restart agent", 8, cx => this.requestRestart(cx), restartNote, canRestart))
      .child(item("sleep-agent", asleep ? "Wake" : "Sleep", 9, sleepAction, sleepNote, canSleep))
      .child(item("close-agent-tree", "Close agent tree…", 10, cx => this.requestCloseAgentTree(cx)))
      .when(canUnpin, el => el.child(item("unpin-agent", "Unpin", 11, unpin)));
  }

  // Why Sleep is off for this agent, in a few words, or "" when it can sleep.
  // The checks Restart agent makes, and cswap's own refusals it can see:
  // a sleep never goes ahead with sub-agents at work or an unknown conversation.
  sleepNote() {
    const info = this.account;
    if (!info) return this.accountError ?? "…";
    if (info.status === "blocked") return "needs you";
    if (info.status === "error") return "error";
    if (info.why_not) return "in a turn";
    const below = working(info).length;
    if (below) return `${below} working below`;
    if (info.conversation === "unknown") return "conversation not found";
    return "";
  }

  // Hand a sleep or a wake to the list: this popup may die before it ends.
  requestSleep(wake, cx) {
    cx.stop_propagation();
    const address = this.menuAddress();
    closeOverlay(props().overlay);
    setShared(SLEEP, { id: nextId(shared(SLEEP)), address, wake });
  }

  // The list's side of a sleep or a wake a menu asked for.
  takeSleep(cx) {
    this.takeJob(SLEEP, "lastSleepId", cx, (job, cx) => {
      if (!job?.address) return;
      job.wake ? this.wake(job.address, cx) : this.sleepNow(job.address, cx);
    });
  }

  // The list's side of a restore the Restore dialog asked for (restore.js).
  takeRestore(cx) {
    this.takeJob(RESTORE, "lastRestoreId", cx, (job, cx) => runRestore(job, cx, {
      cswap: (args, timeout) => cswap(args, timeout, cx, { owner: this }),
      room: probeRoom(),
    }), { traced: "restore", stale: notTaken });
  }

  // The list's side of a placement or park+keep job from drop.js, cswap-pane
  // headers, or menus. Serialized in this long-lived view so jobs never die
  // with a closing pane or popup.
  takePlace(cx) {
    this.takeJob(PLACE, "lastPlaceId", cx, (job, cx) => {
      this.enqueuePlace(job, cx);
    });
  }

  enqueuePlace(job, cx) {
    this.placeQueue.push(job);
    if (this.placing) return;
    this.placing = true;
    cx.spawn(async (cx) => {
      try {
        while (this.placeQueue.length) {
          const next = this.placeQueue.shift();
          try { await this.runPlaceJob(next, cx); }
          catch (error) { notify({ title: `${next.terminal} could not be moved`, body: String(error?.message ?? error), level: "error" }); }
        }
      } finally {
        this.placing = false;
      }
      cx.notify();
    });
  }

  // When a terminal leaves a tab and the tab is left with one terminal while
  // still carrying the leaving terminal's name, rename it to the remaining one.
  renameRemainingTab(oldTabId, oldTabName, leavingName) {
    if (!oldTabId || !oldTabName || !leavingName) return;
    const psNow = panes();
    const left = psNow.filter((p) => p.tab === oldTabId);
    if (left.length !== 1 || !left[0].terminal) return;
    const rem = left[0].terminal;
    const remTab = spaces().flatMap((s) => s.tabs).find((tb) => tb.id === oldTabId);
    const curTabName = remTab?.named ? remTab.name?.trim() : oldTabName;
    if (!curTabName || curTabName !== leavingName) return;
    const remName = nameOf(rem) || left[0].name?.trim() || terminals().find((k) => k.address === rem)?.name?.trim() || null;
    if (remName && remName !== curTabName) run("tab.rename", { id: oldTabId, name: remName });
  }

  // Park a pane (never the last pane of a space when checkOnly is true), wait
  // for herdr to remove it, then re-enable core keep for top-level agents.
  async parkAndKeep(address, cx, checkOnly = true) {
    const ps = panes();
    const sp = spaces();
    const all = terminals();
    const own = ps.find((p) => p.terminal === address);
    if (!own) return true;
    if (checkOnly && onlyPane(own, ps, sp)) {
      notify({ title: `${address} stays in its pane`, body: "It is the only pane in this space; hiding it would close the space.", level: "info", timeout: 5000 });
      return false;
    }
    const oldTabId = own.tab;
    const oldTab = sp.flatMap((s) => s.tabs).find((tb) => tb.id === oldTabId);
    const oldTabName = oldTab?.named ? oldTab.name?.trim() : null;
    const leavingName = shownNameOf(address, ps, sp, all);
    if (leavingName) rememberName(address, leavingName, cx, this);
    const top = !isSubTerm(address, all);
    run("terminal.park", { terminal: address });
    const parked = await waitUntil(cx, () => !panes().some((p) => p.terminal === address), PLACE_TIMEOUT);
    if (parked) {
      forgetPeek(address);
      this.renameRemainingTab(oldTabId, oldTabName, leavingName);
      if (top) {
        await keepHidden(address, cx, this);
      }
    }
    return parked;
  }

  // Dock a terminal as a real split pane to the right of its parent agent's
  // pane (or the focused pane for top-level agents), ~40% wide. Replaces any
  // existing side peek beside the same parent. Falls back to center peek +
  // toast when the parent has no pane or is on another machine.
  async openDockedSidePeek(address, cx) {
    const fallbackCenter = (reason) => {
      run("terminal.peek", { terminal: address });
      notify({ title: `Opened ${address} in center peek`, body: reason, level: "info", timeout: 5000 });
    };
    const findHost = (ps, sp, all) => {
      const k = all.find((x) => x.address === address);
      const liveParent = k?.parent && all.some((p) => p.address === k.parent && p.state === "live") ? k.parent : null;
      if (liveParent) {
        const hp = ps.find((p) => p.terminal === liveParent);
        if (!hp) return { host: null, reason: `Its parent (${liveParent}) has no open pane.` };
        if (machineOf(address) !== paneMachine(hp, sp)) return { host: null, reason: `Its parent (${liveParent}) is on another machine.` };
        return { host: hp, key: liveParent };
      }
      const f = focused();
      const hp = ps.find((p) => p.pane === f?.pane) ?? ps.find((p) => p.focused) ?? null;
      if (!hp || hp.terminal === address) return { host: null, reason: "No other pane is focused to open beside." };
      if (machineOf(address) !== paneMachine(hp, sp)) return { host: null, reason: "The focused pane is on another machine." };
      return { host: hp, key: hp.terminal || hp.pane };
    };

    let ps = panes();
    let sp = spaces();
    let all = terminals();
    const own = ps.find((p) => p.terminal === address);
    let resolved = findHost(ps, sp, all);

    // If it already has a pane in the host's tab, just show and focus it.
    if (own && resolved.host && own.tab === resolved.host.tab) {
      const hostSpace = sp.find((s) => s.tabs.some((tb) => tb.id === own.tab));
      if (hostSpace && !hostSpace.active) run("space.select", { id: hostSpace.id });
      if (hostSpace && !hostSpace.tabs.find((tb) => tb.id === own.tab)?.active) run("tab.select", { id: own.tab });
      run("pane.focus", { pane: own.pane });
      return;
    }

    // If it currently has a pane elsewhere (e.g. clicking Side peek on a pane
    // header), park it first (never closing the last pane of a space).
    if (own) {
      const parked = await this.parkAndKeep(address, cx, true);
      if (!parked) return;
      ps = panes();
      sp = spaces();
      all = terminals();
      resolved = findHost(ps, sp, all);
    }

    if (!resolved.host) { fallbackCenter(resolved.reason); return; }
    const hostPaneId = resolved.host.pane;
    const hostKey = resolved.key;

    // Replace any existing side peek beside the same parent (or in the same tab).
    const existingPeeks = shared(VIEWS)?.peeks ?? {};
    for (const [oldAddr, info] of Object.entries(existingPeeks)) {
      if (oldAddr === address) continue;
      if (info?.parent !== hostKey && info?.tab !== resolved.host.tab) continue;
      if (panes().some((p) => p.terminal === oldAddr)) {
        await this.parkAndKeep(oldAddr, cx, false);
      } else {
        forgetPeek(oldAddr);
      }
    }

    ps = panes();
    sp = spaces();
    all = terminals();
    const liveHost = ps.find((p) => p.pane === hostPaneId) ?? (resolved.key ? ps.find((p) => p.terminal === resolved.key) : null);
    if (!liveHost) { fallbackCenter("The parent pane is no longer open."); return; }

    // Remember both names before the tab becomes a split.
    const movingName = shownNameOf(address, ps, sp, all);
    if (movingName) rememberName(address, movingName, cx, this);
    if (liveHost.terminal) {
      const hostName = shownNameOf(liveHost.terminal, ps, sp, all);
      if (hostName) rememberName(liveHost.terminal, hostName, cx, this);
    }

    // Show the parent's space and tab if not currently visible.
    const hostSpace = sp.find((s) => s.tabs.some((tb) => tb.id === liveHost.tab));
    if (hostSpace && !hostSpace.active) {
      run("space.select", { id: hostSpace.id });
      await waitUntil(cx, () => Boolean(spaces().find((s) => s.id === hostSpace.id)?.active), PLACE_TIMEOUT);
    }
    if (hostSpace && !spaces().find((s) => s.id === hostSpace.id)?.tabs.find((tb) => tb.id === liveHost.tab)?.active) {
      run("tab.select", { id: liveHost.tab });
      await waitUntil(cx, () => Boolean(spaces().find((s) => s.id === hostSpace.id)?.tabs.find((tb) => tb.id === liveHost.tab)?.active), PLACE_TIMEOUT);
    }
    const zoomed = panes().find((p) => p.tab === liveHost.tab && p.zoomed);
    if (zoomed) {
      run("pane.zoom", { pane: zoomed.pane });
      await waitUntil(cx, () => !panes().some((p) => p.tab === liveHost.tab && p.zoomed), 2000);
    }

    const panesBefore = panes().filter((p) => p.tab === liveHost.tab).length;
    run("pane.focus", { pane: liveHost.pane });
    run("terminal.keep", { terminal: address, place: "right" });
    const placed = await waitUntil(cx, () => Boolean(panes().find((p) => p.terminal === address && p.tab === liveHost.tab)), PLACE_TIMEOUT);
    if (!placed) {
      fallbackCenter("herdr did not dock the pane in time.");
      return;
    }
    const newPane = panes().find((p) => p.terminal === address && p.tab === liveHost.tab);
    // Split starts 50/50; nudge the divider right by ~10% so the peek is ~40% wide.
    const area = areaRectFallback();
    const z = Number(settings()?.zoom) || 1;
    if (area && area.w > 0) {
      const delta = Math.round((area.w / z / Math.max(1, panesBefore)) * 0.1);
      if (delta >= 20) run("pane.resize", { pane: liveHost.pane, direction: "right", px: delta });
    }
    if (newPane) {
      saveViews((v) => { v.peeks[address] = { pane: newPane.pane, tab: liveHost.tab, parent: hostKey }; });
      run("pane.focus", { pane: newPane.pane });
    }
  }

  async runPlaceJob(job, cx) {
    if (job.kind === "reopen") {
      try { await this.placeReopened(job, cx); }
      finally { for (const key of job.reopening) this.reopening.delete(key); }
      return;
    }
    if (job.kind === "sidePeek") {
      await this.openDockedSidePeek(job.terminal, cx);
      return;
    }
    if (job.kind === "park") {
      const parked = await this.parkAndKeep(job.terminal, cx, true);
      if (!parked) return;
      if (job.peek === "center") run("terminal.peek", { terminal: job.terminal });
      return;
    }
    if (job.kind === "moveTab") {
      const ps = panes();
      const sp = spaces();
      const all = terminals();
      const fromSp = sp.find((s) => s.id === job.fromSpace);
      const targetSp = sp.find((s) => s.id === job.targetSpace);
      if (!fromSp || !targetSp) return;
      const tab = fromSp.tabs.find((tb) => tb.id === job.fromTab);
      if (!tab) return;
      if ((fromSp.machine ?? null) !== (targetSp.machine ?? null)) {
        notify({ title: `Cannot move ${job.terminal} across machines`, body: "Agents can only move between spaces on the same machine.", level: "warning", timeout: 5000 });
        return;
      }
      if (fromSp.id === targetSp.id) {
        const fromIdx = fromSp.tabs.findIndex((tb) => tb.id === job.fromTab);
        if (fromIdx < 0) return;
        let rawGap = 0;
        if (job.edge !== "first" && job.targetTab) {
          const tIdx = fromSp.tabs.findIndex((tb) => tb.id === job.targetTab);
          if (tIdx < 0) return;
          rawGap = job.edge === "bottom" ? tIdx + 1 : tIdx;
        }
        const finalZero = fromIdx < rawGap ? rawGap - 1 : rawGap;
        if (finalZero === fromIdx) return;
        run("tab.move", { id: job.fromTab, index: finalZero + 1 });
        return;
      }
      // Across spaces on the same machine.
      const tabPanes = ps.filter((p) => p.tab === job.fromTab);
      if (tabPanes.length > 1) {
        notify({ title: "Move a split's agents one at a time", body: "Split tabs can be reordered within a space, not moved whole to another space.", level: "warning", timeout: 5000 });
        return;
      }
      const own = tabPanes[0];
      if (!own?.terminal) return;
      if (onlyPane(own, ps, sp)) {
        notify({ title: `${own.terminal} stays in ${fromSp.name}`, body: "It is the only pane in this space; moving it out would close the space.", level: "info", timeout: 5000 });
        return;
      }
      let rawGap = 0;
      if (job.edge !== "first" && job.targetTab) {
        const tIdx = targetSp.tabs.findIndex((tb) => tb.id === job.targetTab);
        rawGap = tIdx < 0 ? targetSp.tabs.length : (job.edge === "bottom" ? tIdx + 1 : tIdx);
      }
      const targetIndex = rawGap + 1;
      const wasFocused = Boolean(own.focused || focused()?.pane === own.pane || focused()?.terminal === own.terminal);
      const activeSpace = sp.find((s) => s.active);
      const prevSpace = activeSpace?.id ?? null;
      const prevTab = activeSpace?.tabs.find((tb) => tb.active)?.id ?? null;
      const rememberedTabName = tab.named && tab.name?.trim() && tab.name.trim() !== own.program?.name ? tab.name.trim() : null;
      const finalName = rememberedTabName || shownNameOf(own.terminal, ps, sp, all);
      if (finalName) rememberName(own.terminal, finalName, cx, this);
      if ((shared(VIEWS)?.arranged ?? []).some((e) => e.placed === own.terminal)) {
        saveViews((v) => { v.arranged = v.arranged.filter((e) => e.placed !== own.terminal); });
      }
      forgetPeek(own.terminal);
      const wasTop = !isSubTerm(own.terminal, all);
      run("terminal.park", { terminal: own.terminal });
      const parked = await waitUntil(cx, () => !panes().some((p) => p.terminal === own.terminal), PLACE_TIMEOUT);
      if (!parked) {
        notify({ title: `${own.terminal} was not moved`, body: "herdr did not detach the pane in time.", level: "warning" });
        return;
      }
      const liveTargetSp = spaces().find((s) => s.id === targetSp.id);
      if (!liveTargetSp) {
        if (wasTop) await keepHidden(own.terminal, cx, this);
        notify({ title: `${own.terminal} was not moved`, body: `${targetSp.name} is gone. The agent is still running.`, level: "warning" });
        return;
      }
      if (!liveTargetSp.active) {
        run("space.select", { id: targetSp.id });
        const selected = await waitUntil(cx, () => Boolean(spaces().find((s) => s.id === targetSp.id)?.active), PLACE_TIMEOUT);
        if (!selected) {
          if (wasTop) await keepHidden(own.terminal, cx, this);
          notify({ title: `${own.terminal} was not moved`, body: `Could not switch to ${targetSp.name}. The agent is still running.`, level: "warning" });
          return;
        }
      }
      run("terminal.keep", { terminal: own.terminal, place: "tab" });
      const kept = await waitUntil(cx, () => Boolean(panes().find((p) => p.terminal === own.terminal)), PLACE_TIMEOUT);
      if (!kept) {
        if (wasTop) await keepHidden(own.terminal, cx, this);
        notify({ title: `${own.terminal} was not moved`, body: `herdr did not create a tab in ${targetSp.name} in time. The agent is still running.`, level: "warning" });
        return;
      }
      const created = panes().find((p) => p.terminal === own.terminal);
      if (created && finalName) {
        run("tab.rename", { id: created.tab, name: finalName });
        await waitUntil(cx, () => spaces().flatMap((s) => s.tabs).find((tb) => tb.id === created.tab)?.name === finalName, 2000);
      }
      if (created) {
        const afterSp = spaces().find((s) => s.id === targetSp.id);
        const curIdx = afterSp ? afterSp.tabs.findIndex((tb) => tb.id === created.tab) : -1;
        const clamped = afterSp ? Math.max(1, Math.min(targetIndex, afterSp.tabs.length)) : 1;
        if (curIdx !== -1 && curIdx + 1 !== clamped) {
          run("tab.move", { id: created.tab, index: clamped });
          await waitUntil(cx, () => spaces().find((s) => s.id === targetSp.id)?.tabs[clamped - 1]?.id === created.tab, 2000);
        }
      }
      if (wasFocused) {
        if (created) run("pane.focus", { pane: created.pane });
      } else if (prevSpace && prevSpace !== targetSp.id && spaces().some((s) => s.id === prevSpace)) {
        run("space.select", { id: prevSpace });
        await waitUntil(cx, () => Boolean(spaces().find((s) => s.id === prevSpace)?.active), 2000);
        if (prevTab && prevTab !== job.fromTab && spaces().find((s) => s.id === prevSpace)?.tabs.some((tb) => tb.id === prevTab)) {
          run("tab.select", { id: prevTab });
        }
      }
      return;
    }
    if (job.kind === "tab") {
      const ps = panes();
      const sp = spaces();
      const all = terminals();
      const name = shownNameOf(job.terminal, ps, sp, all);
      if (name) rememberName(job.terminal, name, cx, this);
      if ((shared(VIEWS)?.arranged ?? []).some((e) => e.placed === job.terminal)) {
        saveViews((v) => { v.arranged = v.arranged.filter((e) => e.placed !== job.terminal); });
      }
      forgetPeek(job.terminal);
      const own = ps.find((p) => p.terminal === job.terminal);
      if (own) {
        const alone = ps.filter((p) => p.tab === own.tab).length === 1;
        if (alone) {
          run("pane.focus", { pane: own.pane });
          const tab = sp.flatMap((s) => s.tabs).find((tb) => tb.id === own.tab);
          if (name && (!tab?.named || tab.name === own.program?.name)) run("tab.rename", { id: own.tab, name });
          return;
        }
        const parked = await this.parkAndKeep(job.terminal, cx, true);
        if (!parked) return;
      }
      const k = terminals().find((x) => x.address === job.terminal);
      const machine = machineOf(job.terminal);
      const sameMachine = spaces().filter((s) => (s.machine ?? null) === machine);
      if (!sameMachine.length) {
        notify({ title: `No space on ${machine ?? "this computer"}`, body: `Open a space on ${machine ?? "this computer"} first to give ${job.terminal} a tab.`, level: "warning", timeout: 5000 });
        return;
      }
      const where = (k?.labels?.where ?? "").split(" / ")[0];
      const space = (where && sameMachine.find((s) => s.name === where)) || sameMachine.find((s) => s.active) || sameMachine[0];
      if (space && !space.active) run("space.select", { id: space.id });
      run("terminal.keep", { terminal: job.terminal, place: "tab" });
      const kept = await waitUntil(cx, () => Boolean(panes().find((p) => p.terminal === job.terminal)), PLACE_TIMEOUT);
      if (kept && name) {
        const created = panes().find((p) => p.terminal === job.terminal);
        if (created) run("tab.rename", { id: created.tab, name });
      }
      return;
    }
    const ps = panes();
    const sp = spaces();
    const all = terminals();
    const target = ps.find((p) => p.pane === job.target);
    if (!target || target.terminal === job.terminal) return;
    // Refuse cross-machine moves before parking anything.
    if (machineOf(job.terminal) !== paneMachine(target, sp)) {
      notify({ title: `Cannot move ${job.terminal} across machines`, body: "Panes can only be placed in spaces on the terminal's own machine.", level: "warning", timeout: 5000 });
      return;
    }
    const own = ps.find((p) => p.terminal === job.terminal);
    if (own && onlyPane(own, ps, sp)) {
      notify({ title: `${job.terminal} stays in its pane`, body: "It is the only pane in this space; moving it out would close the space.", level: "info", timeout: 5000 });
      return;
    }
    // Remember both terminals' current names before either tab changes shape.
    const movingName = shownNameOf(job.terminal, ps, sp, all);
    if (movingName) rememberName(job.terminal, movingName, cx, this);
    if (target.terminal) {
      const targetName = shownNameOf(target.terminal, ps, sp, all);
      if (targetName) rememberName(target.terminal, targetName, cx, this);
    }
    // Unzoom whichever pane in the target tab is zoomed before placing beside it.
    const zoomed = ps.find((p) => p.tab === target.tab && p.zoomed);
    if (zoomed) {
      run("pane.zoom", { pane: zoomed.pane });
      await waitUntil(cx, () => !panes().some((p) => p.tab === target.tab && p.zoomed), 2000);
    }
    const wasTop = own ? !isSubTerm(job.terminal, all) : false;
    if (own) {
      const oldTabId = own.tab;
      const oldTab = sp.flatMap((s) => s.tabs).find((tb) => tb.id === oldTabId);
      const oldTabName = oldTab?.named ? oldTab.name?.trim() : null;
      run("terminal.park", { terminal: job.terminal });
      const left = await waitUntil(cx, () => !panes().some((p) => p.terminal === job.terminal), PLACE_TIMEOUT);
      if (!left) {
        notify({ title: `${job.terminal} was not placed`, body: "herdr did not finish in time. Try the drag again.", level: "warning" });
        return;
      }
      this.renameRemainingTab(oldTabId, oldTabName, movingName);
    }
    const liveTarget = panes().find((p) => p.pane === job.target);
    if (!liveTarget) {
      if (own && wasTop) await keepHidden(job.terminal, cx, this);
      notify({ title: `${job.terminal} was not placed`, body: "The pane it was dropped on is gone.", level: "warning" });
      return;
    }
    // Clear any side-peek tag now that the user explicitly placed this pane.
    forgetPeek(job.terminal);
    run("pane.focus", { pane: liveTarget.pane });
    run("terminal.keep", { terminal: job.terminal, place: job.zone === "top" || job.zone === "bottom" ? "down" : "right" });
    const placed = await waitUntil(cx, () => Boolean(panes().find((p) => p.terminal === job.terminal && p.tab === liveTarget.tab)), PLACE_TIMEOUT);
    if (!placed) {
      if (own && wasTop) await keepHidden(job.terminal, cx, this);
      notify({ title: `${job.terminal} was not placed`, body: "herdr did not finish in time. Try the drag again.", level: "warning" });
      return;
    }
    const newPane = panes().find((p) => p.terminal === job.terminal && p.tab === liveTarget.tab);
    if (newPane && (job.zone === "left" || job.zone === "top")) {
      run("pane.swap", { pane: newPane.pane, target: liveTarget.pane });
    }
    if (job.zone === "center" && liveTarget.terminal) {
      await this.parkAndKeep(liveTarget.terminal, cx, true);
    }
    // Record the tab's terminals after any center-replace park has resolved.
    const tabTerms = panes().filter((p) => p.tab === liveTarget.tab && p.terminal).map((p) => p.terminal);
    saveViews((v) => {
      v.arranged.push({
        v: ARRANGED_VER,
        tab: liveTarget.tab,
        terminals: tabTerms,
        placed: job.terminal,
        beside: job.beside ?? liveTarget.terminal,
        zone: job.zone,
        at: Date.now(),
      });
    });
  }

  // A reopened agent's terminal gets a tab again: in its old space, under its
  // old name, at its old place among the tabs; then it is shown.
  async placeReopened(job, cx) {
    const live = await waitUntil(cx, () => terminals().some((k) => k.address === job.terminal && k.state === "live"), PLACE_TIMEOUT);
    if (!live) return;
    const local = spaces().filter((s) => !s.machine);
    const target = local.find((s) => s.id === job.space)
      ?? (job.spaceName ? local.find((s) => s.name === job.spaceName) : null)
      ?? local.find((s) => s.active) ?? local[0];
    if (!target) return;
    if (!target.active) {
      run("space.select", { id: target.id });
      await waitUntil(cx, () => Boolean(spaces().find((s) => s.id === target.id)?.active), PLACE_TIMEOUT);
    }
    run("terminal.keep", { terminal: job.terminal, place: "tab" });
    const kept = await waitUntil(cx, () => Boolean(panes().find((p) => p.terminal === job.terminal)), PLACE_TIMEOUT);
    const created = kept ? panes().find((p) => p.terminal === job.terminal) : null;
    if (!created) {
      notify({ title: `${job.name ?? job.terminal} has no tab yet`, body: "It runs in its conversation. Click its row to show it.", level: "warning", timeout: 6000 });
      return;
    }
    if (job.name) {
      run("tab.rename", { id: created.tab, name: job.name });
      await waitUntil(cx, () => spaces().flatMap((s) => s.tabs).find((tb) => tb.id === created.tab)?.name === job.name, 2000);
    }
    if (Number.isFinite(job.index)) {
      const s = spaces().find((x) => x.id === target.id);
      const cur = s ? s.tabs.findIndex((tb) => tb.id === created.tab) : -1;
      const want = s ? Math.max(1, Math.min(job.index + 1, s.tabs.length)) : 1;
      if (cur !== -1 && cur + 1 !== want) {
        run("tab.move", { id: created.tab, index: want });
        await waitUntil(cx, () => spaces().find((x) => x.id === target.id)?.tabs[want - 1]?.id === created.tab, 2000);
      }
    }
    run("pane.focus", { pane: created.pane });
  }

  // Open a terminal by its pane, its arranged split, or its mode.
  openView(address, cx) {
    const ps = panes();
    const pane = ps.find((p) => p.terminal === address);
    if (pane) { run("pane.focus", { pane: pane.pane }); return; }
    const back = arrangedFor(address, ps);
    if (back) {
      this.enqueuePlace({ id: nextId(), kind: "place", terminal: address, target: back.pane, beside: back.beside, zone: back.zone }, cx);
      return;
    }
    const mode = modeOf(address);
    if (mode === "center") { run("terminal.peek", { terminal: address }); return; }
    if (mode === "full") { this.enqueuePlace({ id: nextId(shared(PLACE)), kind: "tab", terminal: address }, cx); return; }
    this.enqueuePlace({ id: nextId(shared(PLACE)), kind: "sidePeek", terminal: address }, cx);
  }

  // Put one agent to sleep and say how it went. The row reads "falling
  // asleep…" meanwhile, as it reads "restarting…" for a restart.
  sleepNow(address, cx) {
    if (busyRows()[address]) return;
    const run = newRun();
    setShared(BUSY, busyStart(busyRows(), address, "falling asleep…", probeRoom() + SLEEP_MS + BUSY_MARGIN_MS, Date.now(), run, { kind: "sleep" }));
    cx.notify();
    cx.spawn(async cx => {
      try {
        const r = await cswap(["herdr", "sleep", address, "--json"], SLEEP_MS, cx, { owner: this });
        if (r.code !== 0) notify({ title: `${address} stays awake`, body: complaint(r), level: "warning" });
        else {
          const done = JSON.parse(r.stdout);
          if (done.asleep) notify({ title: `${address} is asleep`, body: "Click its row to wake it in the same conversation.", level: "success", timeout: 5000 });
          else notify({ title: `${address} stopped, but did not fall asleep`, body: `Start it by hand: ${done.manual}`, level: "warning" });
        }
      } catch (error) {
        notify({ title: `${address} did not sleep`, body: String(error?.message ?? error), level: "error" });
      } finally {
        const next = busyEnd(busyRows(), address, run);
        if (next) setShared(BUSY, next);
      }
      cx.notify();
    });
  }

  // Show an agent: its pane, or open it by its view mode when it has none.
  showAgent(address, cx) {
    this.openView(address, cx);
  }

  syncWaking() {
    const next = [...this.waking.keys()].sort();
    const prev = shared(WAKING);
    if (Array.isArray(prev) && prev.length === next.length && prev.every((x, i) => x === next[i])) return;
    setShared(WAKING, next);
  }

  // Wake a sleeping agent and show it. cswap presses the sleeper's wake key in
  // its terminal and waits for the agent to start; the row keeps "waking…"
  // until the agent reports a status or 20 s elapses, even after the asleep
  // label clears. On another computer, whose cswap can't be asked, the list
  // presses the key itself through herdr.
  // Why a wake key must not go to another computer's terminal now, or null.
  async remoteWakeRefusal(address, cx) {
    const got = await ownCall(cx, () => hc(["get", address, "--json"]), this);
    if (got.code !== 0) return (got.stderr || got.stdout).trim() || "hc get failed";
    try {
      return remoteWakeRefusal(JSON.parse(got.stdout));
    } catch {
      return "hc get printed no JSON";
    }
  }

  wake(address, cx) {
    this.showAgent(address, cx);
    if (this.waking.has(address)) return;
    const startedAt = Date.now();
    this.waking.set(address, startedAt);
    const kind = agentKind(terminals().find((k) => k.address === address), this.lsAsleep?.get(address)?.agent);
    if (kind) this.wakingAgent.set(address, kind);
    this.syncWaking();
    cx.timer.after(WAKE_MAX_MS, (cx) => {
      if (this.waking.get(address) !== startedAt) return;
      this.waking.delete(address);
      this.wakingAgent.delete(address);
      this.syncWaking();
      cx.notify();
    });
    cx.notify();
    cx.spawn(async cx => {
      let failed = false;
      try {
        const remote = Boolean(machineOf(address));
        // Another computer's sleeper wakes on its key, pressed only once its
        // label and the program in front agree that cswap's sleeper is there.
        const why = remote ? await this.remoteWakeRefusal(address, cx) : null;
        const r = why ? null : remote ? await ownCall(cx, () => hc(["keys", address, WAKE_KEY]), this) : await cswap(["herdr", "wake", address, "--json"], 60000, cx, { owner: this });
        if (why) {
          failed = true;
          notify({ title: `${address} was not woken`, body: `No key was pressed: ${why}.`, level: "warning" });
        } else if (r.code !== 0) {
          failed = true;
          notify({ title: `${address} did not wake`, body: remote ? (r.stderr || r.stdout).trim() || "hc keys failed" : complaint(r), level: "error" });
        } else if (!remote) {
          this.lsAsleep?.delete(address);
          const done = JSON.parse(r.stdout);
          if (!done.started) {
            failed = true;
            notify({ title: `${address}: awake?`, body: done.note ? `${done.note}.` : "Enter was pressed, but the agent is not seen running yet. Look at the terminal.", level: "warning" });
          }
        }
      } catch (error) {
        failed = true;
        notify({ title: `${address} did not wake`, body: String(error?.message ?? error), level: "error" });
      }
      if (failed && this.waking.get(address) === startedAt) {
        this.waking.delete(address);
        this.wakingAgent.delete(address);
        this.syncWaking();
      }
      cx.notify();
    });
  }

  // Which terminals sleep. Read once per render from terminals() and agents(),
  // with no command run; sleepState decides (decide.js). A waking terminal
  // stays a sleeping row (up to 20 s) so it never vanishes between the wake
  // and the agent's first status.
  noteAsleep(all, ps, ags, cx) {
    const now = Date.now();
    const shown = new Map();
    const labelled = [];
    const progs = new Map();
    let wakingChanged = false;
    const liveAddrs = new Set();
    const listed = new Map(ags.map((a) => [a.address, a.status]));
    for (const k of all) {
      if (k.state !== "live") continue;
      liveAddrs.add(k.address);
      if (k.program?.agent && k.program.icon) progs.set(k.program.icon, k.program);
      if (k.labels?.[ASLEEP]) labelled.push(k.address);
      const s = sleepState(k, { listed, ls: this.lsAsleep, lsAt: this.lsAt, wokeAt: this.waking.get(k.address), now });
      if ((s.reported || s.expired) && this.waking.has(k.address)) {
        this.waking.delete(k.address);
        this.wakingAgent.delete(k.address);
        wakingChanged = true;
      }
      if (s.asleep) shown.set(k.address, s.at ?? 0);
    }
    for (const address of [...this.waking.keys()]) {
      if (!liveAddrs.has(address)) {
        this.waking.delete(address);
        this.wakingAgent.delete(address);
        wakingChanged = true;
      }
    }
    if (wakingChanged) cx.spawn(() => this.syncWaking());
    // A label that went away was a wake: cswap's older look no longer counts for it.
    for (const address of this.labelled ?? []) if (!labelled.includes(address)) this.lsAsleep?.delete(address);
    this.labelled = labelled;
    const labelKey = labelled.sort().join(" ");
    if (labelKey !== this.labelKey) {
      this.labelKey = labelKey;
      if (labelKey) this.checkAsleepSoon(cx);
    }
    // Every sleeping terminal with a pane, grouped as a list per tab.
    this.sleepTabs = new Map();
    const byAddress = new Map(all.map(k => [k.address, k]));
    for (const p of ps) {
      if (!p.terminal || !shown.has(p.terminal)) continue;
      const k = byAddress.get(p.terminal);
      if (!k) continue;
      if (!this.sleepTabs.has(p.tab)) this.sleepTabs.set(p.tab, []);
      this.sleepTabs.get(p.tab).push({ k, pane: p });
    }
    this.progs = progs;
    this.asleep = shown;
    this.asleepKey = `${[...shown.keys()].sort().join(" ")}|${[...this.waking.keys()].sort().join(" ")}`;
  }

  // Ask cswap which agents sleep, once, a moment from now and at least
  // 5 seconds after the last time. Paused while the window is hidden.
  checkAsleepSoon(cx) {
    if (this.asleepTimer || window()?.visible === false) return;
    const wait = Math.max(1500, this.lsAt + 5000 - Date.now());
    this.asleepTimer = cx.timer.after(wait, (cx) => {
      this.asleepTimer = null;
      if (window()?.visible === false) return;
      this.loadAccounts(cx);
    });
  }

  // ------------------------------------------------------------ closed agents
  // cswap's list of agents whose terminal ended: read at start, a moment
  // after an agent ends, and after a reopen or a forget. One read at a time.
  loadClosed(cx) {
    if (this.closedBusy) { this.closedAgain = true; return; }
    this.closedBusy = true;
    cx.spawn(async (cx) => {
      try {
        const r = await cswap(["herdr", "closed", "--json"], 60000, cx, { owner: this });
        if (r.code === 0 && r.stdout.trim()) this.setClosed(JSON.parse(r.stdout).closed ?? []);
      } catch {}
      this.closedBusy = false;
      if (this.closedAgain) { this.closedAgain = false; this.loadClosed(cx); }
      cx.notify();
    });
  }

  setClosed(list) {
    this.closed = list;
    this.closedKey = JSON.stringify(list);
  }

  loadClosedSoon(cx) {
    if (this.closedTimer) return;
    this.closedTimer = cx.timer.after(2500, (cx) => { this.closedTimer = null; this.loadClosed(cx); });
  }

  // A save a moment after an agent starts, so it can be reopened even if it
  // ends before the next timed save.
  saveSoon(cx) {
    if (this.saveTimer) return;
    this.saveTimer = cx.timer.after(5000, (cx) => {
      this.saveTimer = null;
      cx.spawn(async (cx) => { try { await cswap(["herdr", "save", "--changed", "--json"], 60000, cx, { owner: this }); } catch {} });
    });
  }

  // Read once per render: a plain terminal set not to come back that herdr
  // kept when it showed it in a pane has its keep turned off again
  // (unkeepShown says which, and how often to try). Not one whose choice is
  // changing to another (policyWant): its own job sets keep.
  unkeepNone(all, ps, cx) {
    if (checking()) return;
    const paneOf = new Map();
    for (const p of ps) if (p.terminal && !paneOf.has(p.terminal)) paneOf.set(p.terminal, p.pane);
    const skip = new Set([...(this.policyWant ?? new Map())].filter(([, c]) => c !== "none").map(([a]) => a));
    const { off, seen } = unkeepShown(all, paneOf, this.noneShown, { asleep: this.asleep, skip });
    this.noneShown = seen;
    if (!off.length) return;
    cx.spawn(async (cx) => {
      // spawn runs at once, inside render, where a call never starts (see
      // takeJob): leave render first.
      await cx.sleep(1);
      for (const address of off) {
        try { await ownCall(cx, () => hc(["keep", "--off", address]), this); } catch { /* tried again (unkeepShown) */ }
      }
    });
  }

  // Read once per render: which agents ended or started since the last one,
  // and where each agent's tab sits, remembered so a closed one goes back
  // where it was.
  noteClosed(all, ps, sp, cx) {
    if (checking()) return;
    // Every terminal the list shows, plain ones too: they are saved, closed
    // and reopened like agents.
    const agentsNow = new Set(all.filter((k) => k.state === "live" && ["agent", "sleeper", "plain"].includes(kindOf(k, { asleep: this.asleep }))).map((k) => k.address));
    if (this.lastAgents) {
      if ([...this.lastAgents].some((a) => !agentsNow.has(a))) this.loadClosedSoon(cx);
      if ([...agentsNow].some((a) => !this.lastAgents.has(a))) this.saveSoon(cx);
    }
    this.lastAgents = agentsNow;
    const tabAt = new Map(sp.filter((s) => !s.machine).flatMap((s) => s.tabs.map((tb, i) => [tb.id, { space: s.id, index: i, tab: tb.named ? tb.name?.trim() || null : null }])));
    const now = {};
    for (const p of ps) {
      if (!p.terminal || !agentsNow.has(p.terminal)) continue;
      const at = tabAt.get(p.tab);
      if (at) now[p.terminal] = at;
    }
    const sig = JSON.stringify(now);
    if (sig === this.placesSig) return;
    this.placesSig = sig;
    cx.spawn(() => {
      const kept = { ...(shared(PLACES) ?? {}) };
      const stamp = Date.now();
      let changed = false;
      for (const [address, at] of Object.entries(now)) {
        const was = kept[address];
        if (was && was.space === at.space && was.index === at.index && was.tab === at.tab) continue;
        kept[address] = { ...at, at: stamp };
        changed = true;
      }
      if (!changed) return;
      const keys = Object.keys(kept);
      if (keys.length > PLACES_MAX) {
        keys.sort((a, b) => (kept[a].at ?? 0) - (kept[b].at ?? 0)).slice(0, keys.length - PLACES_MAX).forEach((k) => delete kept[k]);
      }
      setShared(PLACES, kept);
    });
  }

  // A closed agent and its closed sub-agents at any depth, from the root down.
  closedFamily(c) {
    const list = this.closed ?? [];
    const byKey = new Map(list.map((k) => [k.key, k]));
    let root = c;
    for (let n = 0; root.parent_key && byKey.has(root.parent_key) && n < 32; n++) root = byKey.get(root.parent_key);
    const family = [root.key];
    for (let i = 0; i < family.length; i++) {
      for (const k of list) if (k.parent_key === family[i] && !family.includes(k.key)) family.push(k.key);
    }
    return { root, family };
  }

  // Bring a closed agent back in its conversation: cswap starts it again,
  // its closed sub-agents asleep under it, then it gets its old tab back in
  // its old space, under its old name, and is shown. A sub-agent's row
  // brings its parent back with it.
  reopen(c, cx) {
    const { root, family } = this.closedFamily(c);
    if (family.some((key) => this.reopening.has(key))) return;
    for (const x of family) this.reopening.add(x);
    const place = closedPlaceHint(root, shared(PLACES) ?? {});
    const parts = (root.place ?? "").split(" / ");
    const name = reopenName(root, place?.tab);
    cx.notify();
    cx.spawn(async (cx) => {
      let placing = false;
      try {
        const r = await cswap(["herdr", "reopen", root.key, "--json"], 120000, cx, { owner: this });
        const out = r.stdout.trim() ? JSON.parse(r.stdout) : null;
        if (!out?.ok || !out.address) {
          notify({ title: `${name ?? root.terminal} did not reopen`, body: out?.terminals?.[0]?.why ?? complaint(r), level: "error" });
        } else {
          if (name) rememberName(out.address, name, cx, this);
          // Its row gives way to the agent's own at once, not at the next read.
          const back = new Set((out.terminals ?? []).filter((x) => x.now).map((x) => x.key));
          this.setClosed((this.closed ?? []).filter((k) => !back.has(k.key)));
          this.enqueuePlace({
            id: nextId(shared(PLACE)), kind: "reopen", terminal: out.address, name, reopening: family,
            space: place?.space ?? root.space ?? null, spaceName: parts[0]?.trim() || null,
            index: Number.isFinite(place?.index) ? place.index : null,
          }, cx);
          placing = true;
          const [first, ...under] = out.terminals ?? [];
          const asleep = under.filter((x) => x.asleep && x.now).length;
          const note = first?.note;
          // Its account cannot start it: its terminal offers the others.
          const stuck = !out.plain && first?.asleep && note;
          notify({
            title: `${name ?? root.terminal} is back`,
            body: stuck ? `${note[0].toUpperCase()}${note.slice(1)}.` : out.plain
              ? note ? `In its folder. ${note[0].toUpperCase()}${note.slice(1)}.` : out.reran ? "In its folder, running its command again." : "In its folder."
              : asleep ? `In its conversation, with ${asleep} sub-agent${asleep === 1 ? "" : "s"} asleep under it.` : "In its conversation.",
            level: note && (out.plain || stuck) ? "warning" : "success", timeout: stuck ? 10000 : 5000,
          });
        }
      } catch (error) {
        notify({ title: `${name ?? root.terminal} did not reopen`, body: String(error?.message ?? error), level: "error" });
      }
      if (!placing) for (const x of family) this.reopening.delete(x);
      this.loadClosed(cx);
      cx.notify();
    });
  }

  // Take a closed agent, and its sub-agents, off the list for good.
  forgetClosed(c, cx) {
    const { family } = this.closedFamily(c);
    const drop = new Set(family);
    this.setClosed((this.closed ?? []).filter((k) => !drop.has(k.key)));
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        const r = await cswap(["herdr", "closed", "--forget", c.key, "--json"], 30000, cx, { owner: this });
        if (r.code !== 0) notify({ title: `${c.name ?? c.terminal} was not forgotten`, body: complaint(r), level: "error" });
      } catch (error) {
        notify({ title: `${c.name ?? c.terminal} was not forgotten`, body: String(error?.message ?? error), level: "error" });
      }
      this.loadClosed(cx);
    });
  }

  // A closed agent's row: dimmed like a sleeping one, with the time since it
  // was last seen. A click reopens it in its conversation; hovered, the
  // status column offers ✕ to forget it.
  closedRow(t, c, { lines = null, where = null, subs = [] } = {}) {
    const sub = Boolean(lines);
    const id = c.key;
    // A plain terminal has no agent: a terminal's icon, and its own name.
    const prog = c.plain ? null : heldProgram(c.agent, this.progs);
    const pic = c.plain ? svg("mods/workspace-chrome/terminal.svg").size(sub ? 14 : 16).flex_none().text_color(t.foreground) : icon(prog, sub ? 14 : 16, t.foreground);
    const name = c.plain ? c.label || c.name || c.program || c.terminal : c.name || prog.name || c.terminal;
    const reopening = this.reopening.has(id);
    const hoverKey = `closed:${id}`;
    const hovered = this.hovered === hoverKey;
    const ago = c.last_seen ? duration(Math.max(0, Date.now() - c.last_seen * 1000)) : "";
    const cell = (child) => h_flex().w(14).flex_none().items_center().justify_center().child(child);
    const status = reopening
      ? cell(svg("mods/workspace-chrome/spinner.svg").size(12).text_color(t.dim).spin(900))
      : hovered && !sub
        ? h_flex().id(`forget-${id}`).w(14).h(14).flex_none().items_center().justify_center().rounded(4).cursor_pointer()
          .hover((s) => s.bg(t.hover))
          .tooltip(c.plain ? "Forget this terminal" : "Forget this agent")
          .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
          .on_click((_e, cx) => { cx.stop_propagation(); this.forgetClosed(c, cx); })
          .child(svg("mods/workspace-chrome/x.svg").size(11).text_color(t.foreground))
        : cell(svg("mods/workspace-chrome/minus.svg").size(11).text_color(t.dim));
    return h_flex()
      .id(`closed-${id}`)
      .when(sub, (el) => el.pl(TREE_X).pr(8).h(SUB_H).gap(0))
      .when(!sub, (el) => el.px(8).mt(GROUP_GAP).h(ROW_H).gap(9))
      .flex_none()
      .rounded(8)
      .items_center()
      .opacity(reopening ? 0.85 : 0.45)
      .cursor_pointer()
      .hover((s) => s.bg(t.hover).opacity(0.85))
      .tooltip(reopening ? "Reopening…" : c.plain ? closedPlainTip(c, ago) : `Closed${ago ? `, last seen ${ago} ago` : ""}. Click to reopen it in its conversation${sub ? ", with the agent it ran under" : ""}.`)
      .on_hover((on, cx) => {
        if (on) this.hovered = hoverKey;
        else if (this.hovered === hoverKey) this.hovered = null;
        cx.notify();
      })
      .on_click((_e, cx) => this.reopen(c, cx))
      .when(sub, (el) => el.children(treeLines(t, lines)))
      .child(pic ? (sub ? div().mr(8).child(pic) : pic) : div().size(sub ? 0 : 16).flex_none())
      .child(h_flex().flex_1().flex_basis(NAME_BASIS).min_w(0).gap(5).items_center()
        .child(div().min_w(0).truncate().text_color(t.muted).child(where ? `${where} · ${name}` : name))
        .when(reopening && !sub, (el) => el.child(div().flex_none().text_size(11).text_color(t.dim).child("reopening…"))))
      .when(!sub && subs.length > 0, (el) => el.child(this.foldButton(t, id, subs.map((s) => ({ t: { address: s.c.key } })))))
      .when(!sub, (el) => el.child(this.timeColumn()
        .child(div().text_size(11).text_color(t.dim).child(ago))))
      .child(status.when(sub, (el) => el.ml(9)));
  }

  // What a row leads with: the agent's icon, then the icon its machine was
  // given, when it runs on another one. Null with neither. A sub-agent's row has
  // no gap of its own.
  leadIcons(t, pic, machine, sub = false) {
    const where = machineIcon(t, machine, sub ? 13 : 14, this.machineIcons);
    if (!pic && !where) return null;
    if (!where) return sub ? div().mr(8).child(pic) : pic;
    return h_flex().flex_none().gap(6).items_center().when(sub, (el) => el.mr(8))
      .when(Boolean(pic), (el) => el.child(pic))
      .child(div().id(`machine-of-${++this.leadId}`).flex_none().tooltip(`On ${machine}`).child(where));
  }

  hoverRow(address, on, cx) {
    if (on) this.hovered = address;
    else if (this.hovered === address) this.hovered = null;
    cx.notify();
  }

  pinButton(t, address, pinned) {
    return div()
      .id(`pin-${address}`)
      .flex_none()
      .p(2)
      .rounded(4)
      .text_color(t.dim)
      .cursor_pointer()
      .hover((s) => s.bg(t.hover).text_color(t.foreground))
      .tooltip(pinned ? "Unpin" : "Pin to the top")
      .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
      .on_click((_e, cx) => {
        cx.stop_propagation();
        setShared(PINS, togglePin(pinsHere(), address));
        // The row moves away from under the pointer, and no hover-out comes.
        this.hovered = null;
        cx.notify();
      })
      .child(svg(`mods/workspace-chrome/${pinned ? "pin-off" : "pin"}.svg`).size(13));
  }

  // A sleeping agent's row: dimmed, its time asleep in the time column and
  // 💤 in the status column, so it lines up with the rows around it. A click
  // wakes it and shows it; a right-click opens the agent menu with Wake in
  // it. `lines`: a sub-agent's tree lines, for a sub-agent row. `label`: its
  // tab's name. `where`: its space, in views with no space header. The agent
  // it holds comes from its cswap.agent label, so every computer draws its
  // icon; one nobody can tell gets herdr's plain agent icon.
  sleepRow(t, k, { lines = null, label = null, where = null, dragMeta = null, sp = null, subs = [] } = {}) {
    const address = k.address;
    const sub = Boolean(lines);
    const prog = this.heldBy(k);
    const pic = icon(prog, sub ? 14 : 16, t.foreground);
    const title = sleeperTitle(k, prog, this.lsAsleep?.get(address)?.title);
    const name = sleeperName({ address, tab: label, saved: nameOf(address, k), terminal: k.name, title, held: prog.name });
    const waking = this.waking.has(address);
    const at = this.asleep.get(address);
    const slept = at ? duration(Date.now() - at * 1000) : "";
    const pinned = pinsHere()[address] != null;
    const showPin = (pinned || Boolean(dragMeta?.tab)) && this.hovered === address;
    const listDragging = VIEW_PRESS?.mode === "list";
    const overEdge = listDragging && !sub && VIEW_PRESS.over?.kind === "row" && VIEW_PRESS.over.address === address ? VIEW_PRESS.over.edge : null;
    return h_flex()
      .id(`asleep-${address}`)
      .relative()
      .when(sub, el => el.pl(TREE_X).pr(8).h(SUB_H).gap(0))
      .when(!sub, el => el.px(8).mt(GROUP_GAP).h(ROW_H).gap(9))
      .flex_none()
      .rounded(8)
      .items_center()
      .opacity(listDragging && VIEW_PRESS.address === address ? 0.35 : waking ? 0.85 : 0.5)
      .when(!listDragging, (el) => el.cursor_pointer())
      .hover((s) => s.bg(t.hover).opacity(0.85))
      .tooltip(waking ? "Waking up…" : `Asleep${slept ? ` for ${slept}` : ""}. Click to wake it in its conversation.`)
      .when(Boolean(overEdge), (el) => el.child(
        div().absolute().left(8).right(8).h(2).bg(t.accent)
          .when(overEdge === "top", (l) => l.top(0))
          .when(overEdge === "bottom", (l) => l.bottom(0))))
      .on_hover((on, cx) => this.hoverRow(address, on, cx))
      .on_mouse_move((e, cx) => {
        if (VIEW_PRESS?.mode !== "list") return;
        if (!sub && dragMeta?.listEnabled && dragMeta.tab) {
          const edge = e.local_position.y < (e.bounds?.height ?? 30) / 2 ? "top" : "bottom";
          setListTarget({ kind: "row", address, tab: dragMeta.tab, space: dragMeta.space, machine: dragMeta.machine, edge }, sp ?? spaces(), cx);
        } else {
          setListTarget(null, sp ?? spaces(), cx);
        }
      })
      .on_click((e, cx) => { viewDragEnd(cx); if (Date.now() - this.justDraggedAt < 200) return; if (!(e?.modifiers?.control || e?.modifiers?.platform)) this.wake(address, cx); })
      .on_mouse_down("left", (e) => viewPress(address, e, dragMeta))
      .on_mouse_down("right", (_e, cx) => { viewDragEnd(cx); this.openAgentMenu(address, cx, { asleep: true }); })
      .when(sub, el => el.children(treeLines(t, lines)))
      .child(this.leadIcons(t, pic, machineOf(address), sub) ?? div().size(sub ? 0 : 16).flex_none())
      .child(h_flex().flex_1().flex_basis(NAME_BASIS).min_w(0).gap(5).items_center()
        .child(div().min_w(0).truncate().text_color(t.muted).child(where ? `${where} · ${name}` : name))
        .when(waking, el => el.child(div().flex_none().text_size(11).text_color(t.dim).child("waking…"))))
      .when(!sub && subs.length > 0, el => el.child(this.foldButton(t, address, subs)))
      // The same fixed columns as the agent and sub-agent rows.
      .when(this.showAccounts, el => el.child(this.accountLabel(t, address).when(sub, el => el.ml(9))))
      .when(!sub && !this.showAccounts, el => el.child(this.timeColumn()
        .child(showPin ? this.pinButton(t, address, pinned) : div().text_size(11).text_color(t.dim).child(slept))))
      .child((waking
        ? h_flex().w(14).flex_none().items_center().justify_center().child(svg("mods/workspace-chrome/spinner.svg").size(12).text_color(t.dim).spin(900))
        : this.statusCell(t, "asleep")).when(sub, el => el.ml(9)));
  }

  // The program a sleeping terminal holds: its label, else what this
  // computer's cswap saw or is waking, else unknown (decide.js).
  heldBy(k) {
    const local = this.lsAsleep?.get(k?.address)?.agent ?? this.wakingAgent?.get(k?.address);
    return heldProgram(agentKind(k, local), this.progs);
  }

  // A row without a pane opens the way its agent opens (cswap views).
  peek(addr, cx) {
    this.openView(addr, cx);
  }

  // Live sub-agents of `addr`, depth first, each with the tree lines in front of it.
  // `kids`: each live terminal's live children, worked out once per change.
  tree(kids, addr, lead = [], depth = 0) {
    const mine = depth > 32 ? [] : kids.get(addr) ?? [];
    return mine.flatMap((k, i) => {
      const last = i === mine.length - 1;
      return [
        { t: k, lines: [...lead, last ? "└" : "├"] },
        ...this.tree(kids, k.address, [...lead, last ? "" : "│"], depth + 1),
      ];
    });
  }

  // A tab with no agent: its program's icon and the tab's name. A click shows
  // it; a right-click opens herdr's own tab menu (rename, close and the rest).
  tabRow(t, { tab, space, lead }, named) {
    const pic = icon(lead?.program, 16, t.foreground);
    const name = tab.named ? tab.name : lead?.program?.name || lead?.title || "Terminal";
    const on = space.active && tab.active;
    return h_flex()
      .id(`tabrow-${tab.id}`)
      .px(8)
      .mt(GROUP_GAP)
      .h(ROW_H)
      .flex_none()
      .rounded(8)
      .items_center()
      .gap(9)
      .when(on, (el) => el.bg(t.selected))
      .cursor_pointer()
      .hover((s) => s.bg(t.hover))
      .on_mouse_move((_e, cx) => { if (VIEW_PRESS?.mode === "list") setListTarget(null, null, cx); })
      .on_click(() => { if (Date.now() - this.justDraggedAt < 200) return; if (!space.active) run("space.select", { id: space.id }); run("tab.select", { id: tab.id }); })
      .on_mouse_down("right", (_e, cx) => {
        cx.stop_propagation();
        openOverlay({ mod: "menu", kind: "popup", width: 200, props: { tab: "tab", target: { id: tab.id, space: space.id } } });
      })
      .child(this.leadIcons(t, pic, space.machine) ?? div().size(16).flex_none())
      .child(div().flex_1().min_w(0).truncate().text_color(on ? t.foreground : t.muted).child(named ? `${space.name} \u00b7 ${name}` : name));
  }

  // A closed-from-view agent: looks like any other off-screen agent row
  // (normal text, icon, time and status dot — not greyed). A click opens it by
  // its view mode; the agent menu unhides it or shows it beside a pane.
  hiddenRow(t, k, named, sp, now, subs = []) {
    const where = named ? spaceOf(k, sp)?.name : null;
    if (this.asleep.has(k.address)) return this.sleepRow(t, k, { where, subs });
    const pic = icon(k.program, 16, t.foreground);
    const name = agentName({ address: k.address, k, names: shared(NAMES) }) || k.program?.name || k.address;
    const st = kidStatus(k, this.listed);
    const idle = st === "idle";
    const picked = this.selected.has(k.address);
    // A plain terminal has no time; an agent it ran before left one behind.
    const when = kindOf(k, { asleep: this.asleep }) === "plain" ? 0 : this.since(k);
    const primary = name;
    const secondary = named && where ? where : null;
    return h_flex()
      .id(`hidden-${k.address}`)
      .px(8)
      .mt(GROUP_GAP)
      .h(ROW_H)
      .flex_none()
      .rounded(8)
      .items_center()
      .gap(9)
      .when(picked, (el) => el.bg(t.selected))
      .when(VIEW_PRESS?.mode !== "list", (el) => el.cursor_pointer())
      .hover((s) => s.bg(t.hover))
      .when(this.showAccounts && Boolean(when), (el) => el.tooltip(`${st || "running"} for ${duration(now - when)}`))
      .on_mouse_move((_e, cx) => { if (VIEW_PRESS?.mode === "list") setListTarget(null, null, cx); })
      .on_click((e, cx) => { viewDragEnd(cx); if (Date.now() - this.justDraggedAt < 200) return; if (!this.pick(k.address, e, cx)) this.peek(k.address, cx); })
      .on_mouse_down("left", (e) => viewPress(k.address, e, { listEnabled: !named && !this.showAccounts }))
      .on_mouse_down("right", (_e, cx) => { viewDragEnd(cx); this.openAgentMenu(k.address, cx); })
      .child(this.leadIcons(t, pic, machineOf(k.address)) ?? div().size(16).flex_none())
      .child(h_flex().flex_1().flex_basis(NAME_BASIS).min_w(0).gap(5).items_center()
        .child(div().min_w(0).max_w(secondary ? 150 : 200).truncate().text_color(idle ? t.muted : t.foreground).child(primary))
        .when(Boolean(secondary), el => el.child(div().flex_1().min_w(0).truncate().text_color(t.dim).child(`\u00b7 ${secondary}`)))
        .when(Boolean(busyWord(k.address)), el => el.child(div().flex_none().text_size(11).text_color(t.dim).child(busyWord(k.address)))))
      .when(subs.length > 0, el => el.child(this.foldButton(t, k.address, subs)))
      .child(this.showAccounts ? this.accountLabel(t, k.address)
        : this.timeColumn()
          .when(!picked && Boolean(when), el => el.child(div().text_size(11).text_color(t.dim).child(duration(now - when)))))
      .child(busyWord(k.address)
        ? h_flex().w(14).flex_none().items_center().justify_center().child(svg("mods/workspace-chrome/spinner.svg").size(12).text_color(t.dim).spin(900))
        : this.statusCell(t, st, picked));
  }

  // The fold arrow of an agent with sub-agents. It only folds: it never opens,
  // wakes or focuses the agent.
  foldButton(t, address, subs) {
    const sts = subs.map((s) => kidStatus(s.t, this.listed));
    const top = sts.reduce((m, s) => ((RANK[s] ?? 0) > (RANK[m] ?? 0) ? s : m), null);
    const open = !this.folded.has(address);
    return div()
      .id(`fold-${address}`)
      .flex_none()
      .h(18)
      .px(3)
      .gap(3)
      .flex()
      .items_center()
      .rounded(4)
      .text_size(11)
      .text_color(open ? t.dim : statusColor(t, top))
      .cursor_pointer()
      .hover((s) => s.bg(t.hover).text_color(t.foreground))
      .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
      .on_click((_e, cx) => {
        cx.stop_propagation();
        open ? this.folded.add(address) : this.folded.delete(address);
        cx.notify();
      })
      .child(svg(`mods/workspace-chrome/chevron-${open ? "down" : "right"}.svg`).size(11).flex_none())
      .when(!open, (el) => el.child(String(subs.length)));
  };

  // `data`: the draw's own panes(), spaces() and terminals(). Reading them here
  // copied every terminal once per row, and with a few dozen sub-agents on screen
  // the draw ran past the 50 ms or so herdr gives it.
  subRow(t, s, shown, compact, data, dragMeta = null) {
    if (this.asleep.has(s.t.address)) return this.sleepRow(t, s.t, { lines: s.lines, dragMeta });
    const k = s.t;
    const st = kidStatus(k, this.listed);
    const pic = icon(k.program, 14, t.foreground);
    const on = k.address === shown;
    const picked = this.selected.has(k.address);
    return h_flex()
      .id(`sub-${k.address}`)
      .pl(TREE_X)
      .pr(8)
      .rounded(8)
      .h(SUB_H)
      .flex_none()
      .gap(0)
      .items_center()
      .when(on, (el) => el.bg(t.raised))
      .when(picked, (el) => el.bg(t.selected))
      .hover((s) => s.bg(t.hover))
      // Sub-agent rows are never list-reorder drop targets.
      .on_mouse_move((_e, cx) => { if (VIEW_PRESS?.mode === "list") setListTarget(null, null, cx); })
      // One with a pane of its own (opened as a tab, or beside a pane) is shown there; one without opens by its view mode.
      .on_click((e, cx) => {
        viewDragEnd(cx);
        if (Date.now() - this.justDraggedAt < 200) return;
        if (this.pick(k.address, e, cx)) return;
        const pane = this.paneOf?.get(k.address);
        pane ? run("pane.focus", { pane }) : this.peek(k.address, cx);
      })
      .on_mouse_down("left", (e) => viewPress(k.address, e, dragMeta))
      .on_mouse_down("right", (_e, cx) => { viewDragEnd(cx); this.openAgentMenu(k.address, cx); })
      .children(treeLines(t, s.lines))
      .children([this.leadIcons(t, pic, machineOf(k.address), true)].filter(Boolean))
      .child(div().flex_1().flex_basis(NAME_BASIS).min_w(0).truncate().text_color(on ? t.foreground : t.muted).child(shownNameOf(k.address, data.ps, data.sp, data.all) || k.template || k.program?.name || k.address))
      // The same columns as an agent row, which has a 9px gap between them.
      .when(this.showAccounts, el => el.child(this.accountLabel(t, k.address).ml(9)))
      .child(this.statusCell(t, st, picked).ml(9));
  }

  // A state mark. Needs input: a pill saying "Needs you" (in 14 px, as in the
  // rail and on a folded heading, a yellow halo with a dot); an error: a red
  // "!" ("Error" where there is room). Working spins; idle is a ring, done a
  // dot. `compact`: 14 px.
  status(t, a, compact = false) {
    const color = statusColor(t, a.status);
    if (a.status === "asleep") return div().flex_none().text_size(10.5).child("\u{1F4A4}");
    if (a.status === "working") return svg("mods/workspace-chrome/spinner.svg").size(12).mx(1).flex_none().text_color(t.working).spin(900);
    if (a.status === "blocked" && compact) return div().size(14).flex_none().rounded_full().bg(color + "33").flex().items_center().justify_center().child(div().size(6).rounded_full().bg(color));
    if (a.status === "error" && compact) return div().size(14).flex_none().rounded(4).bg(color + "26").text_size(10.5).font_bold().text_color(color).flex().items_center().justify_center().child("!");
    if (a.status === "blocked" || a.status === "error") return div().flex_none().whitespace_nowrap().px(6).h(18).rounded(5).bg(color + "26").text_size(10.5).font_semibold().text_color(color).flex().items_center().child(a.status === "error" ? "Error" : "Needs you");
    // Idle: a ring; done: a dot.
    if (a.status === "idle") return div().size(7).mx(3).flex_none().rounded(4).border(1.5).border_color(t.idle ?? t.dim);
    return div().size(7).mx(3).flex_none().rounded(4).bg(a.status === "done" ? color : t.dim + "00");
  }

  // Everything the list works out from herdr's live data: who is listed
  // where and in what order, and which sub-agents sit under whom. Kept until
  // that data changes, so a hover, a fold or the 30-second tick only redraws
  // the rows. `data`: agents(), terminals(), panes() and spaces(), read once.
  model(data, collapsed, byPriority) {
    const { ags, all, ps, sp } = data;
    const namesObj = shared(NAMES) ?? {};
    const namesKey = [...Object.keys(namesObj).sort().map(k => `${k}=${namesObj[k]}`), ...[...PENDING_NAMES].map(([a, n]) => `${a}~${n}`)].join("\u0001");
    const pins = pinsHere();
    const pinsKey = `${Object.keys(pins).sort().join(" ")}|${[...hiddenMachines()].join(" ")}`;
    const sig = (xs, f) => xs.map(f).join("\u0002");
    const places = shared(PLACES) ?? {};
    const closedSig = JSON.stringify((this.closed ?? []).map((c) => closedPlaceHint(c, places)));
    const key = [
      collapsed, byPriority, this.showHidden, this.changedRev ?? 0, this.held?.address, this.held?.rank, this.asleepKey, namesKey, pinsKey, this.closedKey, closedSig,
      [...(this.lsAsleep?.entries() ?? [])].map(([a, r]) => `${a}:${r.agent}:${r.title ?? ""}`).join(" "),
      sig(ags, a => [a.address, a.status, a.focused, a.pane, a.tab, a.space, a.space_name, a.title, a.seq, a.program?.key].join("\u0001")),
      sig(all, k => [k.address, k.parent, k.state, k.status, k.name, k.title, k.labels?.where, k.labels?.[NAME], k.labels?.[AGENT], k.labels?.[UTILITY], k.program?.key, k.program?.name, k.program?.agent].join("\u0001")),
      sig(ps, p => [p.pane, p.tab, p.terminal, p.focused, p.name, p.title, p.program?.key, p.program?.name].join("\u0001")),
      sig(sp, s => [s.id, s.name, s.machine, s.active, ...s.tabs.map(tb => `${tb.id}:${tb.name}:${tb.named}:${tb.active}`)].join("\u0001")),
      machines().map(m => `${m.name}:${m.layout}`).join(","),
    ].join("\u0003");
    if (key === this.modelKey) return this.cached;

    // `listed`: agents and their status; plain rows report none.
    const listed = new Map(ags.filter((a) => !a.plain).map((a) => [a.address, a.status]));
    const paneOf = new Map(ags.map((a) => [a.address, a.pane]));
    const live = new Map(all.filter((k) => k.state === "live").map((k) => [k.address, k]));
    // The name given to a terminal by its record, label and pane (names.js
    // givenName); a tab's only when it is alone there (`tab`).
    const givenOf = (address, pane = null, tab = null) => givenName({ record: recordOf(address, namesObj), label: ownerLabel(live.get(address)), pane: pane?.name, tab });
    // Pinned agents without a pane still belong under Pinned. Other agents
    // without a pane appear under their parent or in the optional hidden rows.
    const withPane = new Set(ps.map((p) => p.terminal).filter(Boolean));
    const withoutPane = [...live.values()].filter((k) => !withPane.has(k.address) && ["agent", "sleeper", "plain"].includes(kindOf(k, { asleep: this.asleep })));
    const [pinnedHidden, unpinnedHidden] = splitPinned(withoutPane, pins);
    const hidden = unpinnedHidden.filter((k) => !live.has(k.parent));
    const shownHidden = this.showHidden ? hidden : [];
    // Agents whose terminal ended. One with no closed parent is a row in the
    // space it was in, at its old tab's place; its closed sub-agents sit under it.
    const closedAll = this.closed ?? [];
    const closedSet = new Set(closedAll.map((c) => c.key));
    const closedKids = new Map();
    for (const c of closedAll) {
      if (!c.parent_key || !closedSet.has(c.parent_key)) continue;
      if (!closedKids.has(c.parent_key)) closedKids.set(c.parent_key, []);
      closedKids.get(c.parent_key).push(c);
    }
    const closedRoots = closedAll.filter((c) => !closedSet.has(c.parent_key));
    const closedTree = (key, lead = [], depth = 0) => {
      const mine = depth > 32 ? [] : closedKids.get(key) ?? [];
      return mine.flatMap((c, i) => {
        const last = i === mine.length - 1;
        return [{ c, lines: [...lead, last ? "\u2514" : "\u251c"] }, ...closedTree(c.key, [...lead, last ? "" : "\u2502"], depth + 1)];
      });
    };
    const local = sp.filter((s) => !s.machine);
    const closedPlace = (c) => {
      const p = closedPlaceHint(c, places);
      const s = savedSpace(local, [p?.space, c.space], c.place);
      return { c, space: s, index: s && p?.space === s.id && Number.isFinite(p.index) ? p.index : Infinity };
    };
    const closedPlaced = closedRoots.map(closedPlace);
    const tabById = new Map(sp.flatMap((s) => s.tabs.map((tb) => [tb.id, tb])));
    const spaceByTab = new Map(sp.flatMap((s) => s.tabs.map((tb) => [tb.id, s])));
    const panesOf = new Map();
    for (const p of ps) {
      if (!panesOf.has(p.tab)) panesOf.set(p.tab, []);
      panesOf.get(p.tab).push(p);
    }
    // Every sleeping agent with a pane (each tab may hold several in a split).
    const sleepPaneEntries = [];
    for (const [tabId, entries] of this.sleepTabs ?? []) {
      const tab = tabById.get(tabId);
      const space = spaceByTab.get(tabId);
      if (!tab || !space) continue;
      const singlePane = (panesOf.get(tabId)?.length ?? 0) === 1;
      for (const { k, pane } of entries) {
        // The pane runs cswap's sleeper: only the held agent's own name is no name.
        const held = this.heldBy(k);
        const label = givenOf(k.address, pane, tabName(tab, singlePane, programNames(pane, k, [held.name, held.key])));
        sleepPaneEntries.push({ k, pane, tab, space, label });
      }
    }
    const [pinnedSleep, unpinnedSleep] = splitPinned(sleepPaneEntries, pins, (e) => e.k.address);
    // Pinned rows are roots of their own trees, awake or asleep.
    const pinnedRoots = new Set([
      ...ags.filter((a) => pins[a.address] != null).map((a) => a.address),
      ...pinnedSleep.map((e) => e.k.address),
      ...pinnedHidden.map((k) => k.address),
    ]);
    const kids = new Map();
    for (const k of live.values()) {
      if (!live.has(k.parent) || pinnedRoots.has(k.address)) continue;
      if (kindOf(k, { asleep: this.asleep }) === "utility") continue;
      if (!kids.has(k.parent)) kids.set(k.parent, []);
      kids.get(k.parent).push(k);
    }
    const trees = new Map();
    const treeOf = (addr) => {
      if (!trees.has(addr)) trees.set(addr, this.tree(kids, addr));
      return trees.get(addr);
    };
    // A sub-agent with a pane of its own (awake or asleep) is listed once:
    // under its parent, whenever any live ancestor is drawn with its tree.
    // The rail draws no trees, so there it keeps a row of its own.
    const drawn = new Set([
      ...ags.map((a) => a.address),
      ...sleepPaneEntries.map((e) => e.k.address),
      ...pinnedHidden.map((k) => k.address),
      ...shownHidden.map((k) => k.address),
    ]);
    const hasDrawnAncestor = (addr) => {
      const seen = new Set([addr]);
      for (let k = live.get(addr), n = 0; k?.parent && live.has(k.parent) && n < 64; n++) {
        if (seen.has(k.parent)) return false;
        seen.add(k.parent);
        if (drawn.has(k.parent)) return true;
        k = live.get(k.parent);
      }
      return false;
    };
    const nested = new Set(collapsed ? [] : ags.filter((a) => !pinnedRoots.has(a.address) && hasDrawnAncestor(a.address)).map((a) => a.address));
    const nestedSleep = new Set(collapsed ? [] : unpinnedSleep.filter((e) => hasDrawnAncestor(e.k.address)).map((e) => e.k.address));
    const topSleep = unpinnedSleep.filter((e) => !nestedSleep.has(e.k.address));

    let list = ags.filter((a) => !nested.has(a.address));
    const urgency = new Map(list.map((a) => [a.address, Math.max(this.rank(a), ...treeOf(a.address).map((s) => RANK[kidStatus(s.t, listed)] ?? 0))]));
    const rankOf = (a) => urgency.get(a.address);
    if (byPriority) list = [...list].sort((x, y) => rankOf(y) - rankOf(x) || this.since(y) - this.since(x) || y.seq - x.seq);
    const [pinned, rest] = splitPinned(list, pins);
    list = [...pinned, ...rest];
    // agent.next and the rest go down the list as drawn, sub-agents with a pane included.
    const order = list.flatMap((a) => [a.address, ...treeOf(a.address).map((s) => s.t.address).filter((x) => nested.has(x))]);
    const ordered = new Set(order);
    for (const x of nested) if (!ordered.has(x)) order.push(x);

    // A row reads "space · detail": the detail is a tab someone named, the
    // terminal's remembered name (so moving or splitting never changes its row),
    // or the agent's own title — never an automatic tab number unless two rows
    // would otherwise read the same.
    const labelOf = new Map(ags.map((a) => {
      const tab = tabById.get(a.tab);
      const tabPanes = tab ? (panesOf.get(tab.id) ?? []) : [];
      const pane = tabPanes.find((p) => p.terminal === a.address) ?? ps.find((p) => p.pane === a.pane);
      if (tab && tabPanes.length > 1) {
        const prog = pane?.program?.name || a.program?.name;
        const liveTitle = tellingTitle(pane?.title, pane?.program ?? a.program);
        return [a.address, givenOf(a.address, pane) || liveTitle || tellingTitle(a.title, a.program) || a.title || prog || ""];
      }
      if (tab) {
        return [a.address, loneTabLabel({
          given: givenOf(a.address, pane, tabName(tab, true, programNames(pane, live.get(a.address)))),
          record: recordOf(a.address, namesObj),
          telling: tellingTitle(pane?.title, pane?.program ?? a.program),
          program: a.program?.name,
          tabTitle: title(tab, pane ?? lead(tab, tabPanes)),
        })];
      }
      return [a.address, givenOf(a.address) || tellingTitle(a.title, a.program) || a.title || a.program?.name || ""];
    }));
    const detail = new Map(list.map((a) => [a.address, /^\d+$/.test(labelOf.get(a.address)) ? null : labelOf.get(a.address)]));
    const seen = {};
    for (const a of list) { const k = `${a.space_name}\u0000${detail.get(a.address) ?? ""}`; seen[k] = (seen[k] ?? 0) + 1; }
    for (const a of list) {
      if (detail.get(a.address) == null && seen[`${a.space_name}\u0000`] > 1) detail.set(a.address, labelOf.get(a.address));
    }

    // Groups in list order: pinned, then priority sections or spaces.
    const pinnedGroup = { id: "pinned", label: "Pinned", status: null, members: pinned, sleepers: pinnedSleep, hidden: pinnedHidden };
    let groups = groupTotal(pinnedGroup) ? [pinnedGroup] : [];
    // Every terminal in a tab, agent or plain, awake or asleep, has a row of
    // its own. A tab with none (only a mod's pane) gets a tab row.
    const withAgent = new Set([...ags.map((a) => a.tab), ...(this.sleepTabs?.keys() ?? [])]);
    const nestedTabs = new Set([
      ...ags.filter((a) => nested.has(a.address)).map((a) => a.tab),
      ...sleepPaneEntries.filter((e) => nestedSleep.has(e.k.address)).map((e) => e.tab.id),
    ]);
    const pinnedSpaces = new Set([...pinned.map((a) => a.space), ...pinnedSleep.map((e) => e.space.id)]);
    // A tab that holds only cswap's own terminals gets no row either.
    const ownOnly = (tb) => {
      const mine = panesOf.get(tb.id) ?? [];
      return mine.length > 0 && mine.every((p) => p.terminal && kindOf(live.get(p.terminal), { asleep: this.asleep }) === "utility");
    };
    const plainOf = (s) => s.tabs.filter((tb) => !withAgent.has(tb.id) && !ownOnly(tb)).map((tb) => {
      const mine = panesOf.get(tb.id) ?? [];
      return { tab: tb, space: s, lead: mine.find((p) => p.focused) ?? mine[0] };
    });
    if (byPriority) {
      // Plain terminals have no status to rank: they go with the Terminals,
      // unless something in their tree needs ranking (a sub-agent at work).
      const quiet = (a) => a.plain && !rankOf(a);
      const plainRest = rest.filter(quiet);
      groups.push(...sections(rest.filter((a) => !quiet(a)), (a) => {
        const r = rankOf(a) || RANK.idle;
        return { id: `sec-${r}`, label: SECTION[r], status: SECTION_STATUS[r] };
      }));
      // Tabs with no agent, sleeping agents with panes, and hidden agents: Terminals group at the end.
      const plain = sp.flatMap(plainOf);
      if (plainRest.length || topSleep.length || plain.length || shownHidden.length) {
        groups.push({ id: "terminals", label: "Terminals", status: null, members: plainRest, sleepers: topSleep, tabs: plain, hidden: shownHidden });
      }
      if (closedPlaced.length) groups.push({ id: "closed", label: "Closed", status: null, members: [], closed: closedPlaced });
    } else {
      // Every space has a header, an empty one too. Hidden agents go under
      // the space they were last in, or under "No space".
      const awakeIn = bySpace(rest, (a) => a.space);
      const asleepIn = bySpace(topSleep, (e) => e.space.id);
      const hiddenIn = bySpace(shownHidden, (k) => spaceOf(k, sp)?.id);
      const closedIn = bySpace(closedPlaced, (e) => e.space?.id);
      const homeless = hiddenIn.none;
      const closedHomeless = closedIn.none;
      const spaceGroup = (s) => ({
        id: `sp-${s.id}`, label: s.name, space: s.id, info: s, status: null,
        members: awakeIn.of(s.id), sleepers: asleepIn.of(s.id), tabs: plainOf(s), hidden: hiddenIn.of(s.id), closed: closedIn.of(s.id),
        onlySubs: s.tabs.some((tb) => nestedTabs.has(tb.id)),
        onlyPinned: pinnedSpaces.has(s.id),
      });
      // Hidden agents whose space is gone, and closed ones with no place: "No space".
      const noSpace = (id, hidden, closed) => (hidden.length || closed.length ? [{ id, label: NO_SPACE, status: null, members: [], hidden, closed }] : []);
      // A heading per machine, this computer first, once there is more than one.
      // Each machine's section holds its spaces and its own "No space"; `under`
      // names the heading's fold (kept by machine name on this computer).
      const ms = machineList(sp);
      if (ms.length > 1) {
        const known = new Set(ms.map((m) => m.name));
        const homeOf = (k) => (known.has(machineOf(k.address)) ? machineOf(k.address) : null);
        groups = [...groups, ...ms.flatMap((m) => {
          const fold = machineFoldKey(m.name);
          const mine = [
            ...sp.filter((s) => (s.machine ?? null) === m.name).map(spaceGroup),
            // Closed agents are this computer's: its cswap lists them.
            ...noSpace(m.name ? `elsewhere-${m.name}` : "elsewhere", homeless.filter((k) => homeOf(k) === m.name), m.name ? [] : closedHomeless),
          ].map((g) => ({ ...g, under: fold }));
          return [{ id: `machine-${m.name ?? "local"}`, machine: m, fold }, ...mine];
        })];
      } else {
        groups = [...groups, ...sp.map(spaceGroup), ...noSpace("elsewhere", homeless, closedHomeless)];
      }
    }

    // Each group's most urgent state, sub-trees included (groupTop).
    const topOf = (a) => urgent([a.status, ...treeOf(a.address).map((x) => kidStatus(x.t, listed))]);
    for (const g of groups) if (g.members) g.top = urgent(g.members.map(topOf));

    this.modelKey = key;
    this.cached = { list, pinnedGroup, order, listed, paneOf, treeOf, closedTree, labelOf, detail, groups, hidden, headed: groups.some((g) => g.machine) };
    return this.cached;
  }

  // The Spaces popup's request: unfold the space, bring it into view and
  // select its first agent (or the space, when it has none). Runs inside
  // cx.spawn so render never calls run() or setShared().
  takeGoto(m, collapsed, sp, cx) {
    this.takeJob(GOTO, "lastGotoId", cx, (job, cx) => {
      if (!job?.space) return;
      const first = m.list.find((a) => a.space === job.space);
      if (first) run("pane.focus", { pane: first.pane });
      else run("space.select", { id: job.space });
      this.folded.delete(`sp-${job.space}`);
      // Its machine's section too, when the list has machine headings.
      const space = sp.find((s) => s.id === job.space);
      if (space) this.folded.delete(machineFoldKey(space.machine ?? null));
      let at = collapsed ? m.list.indexOf(first) : m.groups.findIndex((g) => g.space === job.space);
      if (!collapsed && at < 0) {
        at = m.groups.findIndex((g) =>
          (g.members ?? []).some((a) => a.space === job.space)
          || (g.sleepers ?? []).some((e) => e.space.id === job.space)
          || (g.tabs ?? []).some((tb) => tb.space.id === job.space)
          || (g.hidden ?? []).some((k) => spaceOf(k, sp)?.id === job.space));
      }
      if (at >= 0) {
        if (!collapsed && m.groups[at]?.id) this.folded.delete(m.groups[at].id);
        this.scroll.scroll_to_item(at);
      }
      cx.notify();
    }, { once: false });
  }

  // Complete or cancel a list reorder/cross-space move on left mouse-up.
  finishListDrag(e, cx) {
    const press = VIEW_PRESS;
    VIEW_PRESS = null;
    if (!press || press.mode !== "list") return;
    this.justDraggedAt = Date.now();
    const b = e?.bounds;
    const inside = !b || !(b.width > 0 && b.height > 0)
      || (e.position.x >= b.x && e.position.x <= b.x + b.width && e.position.y >= b.y && e.position.y <= b.y + b.height);
    if (inside && press.over) {
      this.enqueuePlace({
        id: nextId(shared(PLACE)),
        kind: "moveTab",
        terminal: press.address,
        fromTab: press.tab,
        fromSpace: press.space,
        targetSpace: press.over.space,
        targetTab: press.over.tab ?? null,
        edge: press.over.edge,
      }, cx);
    } else if (inside && press.rejected === "split") {
      notify({ title: "Move a split's agents one at a time", body: "Split tabs can be reordered within a space, not moved whole to another space.", level: "warning", timeout: 5000 });
    } else if (inside && press.rejected === "machine") {
      notify({ title: `Cannot move ${press.address} across machines`, body: "Agents can only move between spaces on the same machine.", level: "warning", timeout: 5000 });
    }
    cx.notify();
  }

  // A space with nothing to list: it says so, and a click opens a shell tab there.
  emptyRow(t, g, sp) {
    const s = g.info;
    const subs = g.onlySubs;
    const pinned = !subs && g.onlyPinned;
    const text = subs ? "only sub-agents, listed under their parent"
      : pinned ? "pinned at the top"
      : "empty · + new tab";
    const tip = subs ? "Its agents are sub-agents, listed under the agent that started them."
      : pinned ? "Its agents are pinned at the top of the list."
      : `Open a shell tab in ${s.name}`;
    return h_flex()
      .id(`empty-${s.id}`)
      .pl(33)
      .pr(8)
      .mt(GROUP_GAP)
      .h(SUB_H)
      .flex_none()
      .rounded(8)
      .items_center()
      .text_size(12)
      .text_color(t.dim)
      .when(VIEW_PRESS?.mode !== "list", (el) => el.cursor_pointer())
      .hover((el) => el.bg(t.hover).text_color(t.foreground))
      .tooltip(tip)
      .on_mouse_move((_e, cx) => {
        if (VIEW_PRESS?.mode !== "list") return;
        setListTarget({ kind: "space", space: s.id, machine: s.machine ?? null, edge: "first" }, sp, cx);
      })
      .on_click(() => {
        if (Date.now() - this.justDraggedAt < 200) return;
        (subs || pinned) ? run("space.select", { id: s.id }) : run("tab.new", { space: s.id });
      })
      .child(div().flex_1().min_w(0).truncate().child(text));
  }

  render(cx) {
    const t = theme();
    viewport();
    if (props()?.rename) return this.renameDialog(t);
    if (props()?.agentAddress) {
      if (props().confirmClose) return this.closeConfirmation(t);
      if (props().confirmEnd) return this.endConfirmation(t);
      if (props().confirmSwitch) return this.switchConfirmation(t);
      if (props().accounts) return this.accountMenu(t);
      if (props().openAsMenu) return this.openAsMenu(t);
      if (props().restoreMenu) return this.restoreMenu(t);
      return props().group ? this.groupMenu(t) : props().plain ? this.terminalMenu(t) : this.agentMenu(t);
    }
    if (props()?.sortMenu) return this.sortMenu(t);
    if (props()?.spacesMenu) return spacesMenu(this, t);
    if (props()?.machinesMenu) return machinesMenu(this, t);
    if (props()?.restore) return restoreDialog(this, t, cx);
    this.takeSwitch(cx);
    this.settleLate(cx);
    this.syncDeadline(cx);
    this.takeSleep(cx);
    this.takeRestore(cx);
    this.takeSpawn(cx);
    this.takePlace(cx);
    this.takeRename(cx);
    this.takePolicy(cx);
    this.startTick(cx);
    const clearId = shared(CLEAR);
    if (clearId && clearId !== this.lastClearId) {
      this.lastClearId = clearId;
      this.selected.clear();
      cx.spawn(() => { if (shared(CLEAR) === clearId) setShared(CLEAR, null); });
    }
    const collapsed = narrow();
    const sort = sortOf();
    // herdr's live data, read once: each read copies the whole list.
    const all0 = terminals();
    // An agent's error is its own state, not "needs you" (decide.js withErrors).
    const data = { ags: withErrors(agents(), all0), all: all0, ps: panes(), sp: spaces() };
    const now0 = Date.now();
    // The Machines panel may have renamed a machine's folds.
    this.folded.sync();
    const all = data.all;
    this.noteAsleep(all, data.ps, data.ags, cx);
    this.noteClosed(all, data.ps, data.sp, cx);
    this.unkeepNone(all, data.ps, cx);
    // Plain terminals with a pane are rows too, shaped like agents (decide.js
    // plainRows): what is asleep is known only now, and a sleeper is no plain one.
    const agentsOnly = data.ags;
    data.ags = [...agentsOnly, ...plainRows(data.ps, data.sp, all, { asleep: this.asleep, listed: new Map(agentsOnly.map((a) => [a.address, a.status])) })];
    const liveSet = new Set(all.filter((k) => k.state === "live").map((k) => k.address));
    prunePendingNames(all, now0);
    // An agent that ended is no longer selected.
    for (const address of this.selected) if (!liveSet.has(address)) this.selected.delete(address);
    this.keepPins(all, cx);
    this.fixLabels(all, cx);
    // One name in its three places (saved, a lone tab, the pane), for every
    // terminal with a pane: the newest rename goes to the other two.
    this.syncNames(data.ps, data.sp, all, cx);
    // A name in a tab or a pane is the saved name too (syncNames), so it
    // outlives the pane: closed, parked or hidden outside the list's buttons.
    const names = shared(NAMES);
    const panesByTab = new Map();
    const withPaneNow = new Set();
    for (const p of data.ps) {
      if (p.terminal) withPaneNow.add(p.terminal);
      if (!panesByTab.has(p.tab)) panesByTab.set(p.tab, []);
      panesByTab.get(p.tab).push(p);
    }
    // Drop orphaned docked-peek entries (e.g. closed or unsplit outside our buttons).
    const peeks = shared(VIEWS)?.peeks;
    if (peeks && !this.placing && !this.pruningPeeks) {
      const deadPeeks = Object.entries(peeks).filter(([addr, info]) => {
        if (!liveSet.has(addr)) return true;
        const tabPanes = info?.tab ? (panesByTab.get(info.tab) ?? []) : [];
        return tabPanes.length <= 1 || !tabPanes.some((p) => p.terminal === addr);
      });
      if (deadPeeks.length) {
        this.pruningPeeks = true;
        cx.spawn(() => {
          try {
            saveViews((v) => {
              for (const [addr] of deadPeeks) {
                const info = v.peeks[addr];
                if (!info) continue;
                const psNow = panes();
                const tabPanes = psNow.filter((p) => p.tab === info.tab);
                if (tabPanes.length <= 1 || !tabPanes.some((p) => p.terminal === addr)) delete v.peeks[addr];
              }
            });
          } finally {
            this.pruningPeeks = false;
          }
        });
      }
    }
    // A name outlives nothing: drop the ones of terminals that are gone (re-read inside spawn).
    if (names && all.length && !this.pruningNames && Object.keys(names).some((a) => !liveSet.has(a))) {
      this.pruningNames = true;
      cx.spawn(() => {
        try {
          const curNames = shared(NAMES);
          if (!curNames) return;
          const liveNow = new Set(terminals().filter((k) => k.state === "live").map((k) => k.address));
          if (!liveNow.size) return;
          const left = Object.fromEntries(Object.entries(curNames).filter(([a]) => liveNow.has(a)));
          if (Object.keys(left).length !== Object.keys(curNames).length) setShared(NAMES, left);
        } finally {
          this.pruningNames = false;
        }
      });
    }
    // Herdr's Spaces list colored new spaces; this layout has none, so the list does (re-read inside spawn).
    if (!this.updatingColors && nextColors(data.sp)) {
      this.updatingColors = true;
      cx.spawn(() => {
        try {
          const kept = nextColors(spaces());
          if (kept) setShared("space.colors", kept);
        } finally {
          this.updatingColors = false;
        }
      });
    }
    const shown = focused()?.agent;
    const now = Date.now();
    const liveHidden = all.filter((k) => k.state === "live" && (k.program?.agent || this.asleep.has(k.address)) && !withPaneNow.has(k.address));
    // A plain terminal has no status, so no time of its own.
    this.track(agentsOnly, now, liveHidden);
    this.hold(agentsOnly);
    const byPriority = sort.id === "priority";
    // Machines hidden here leave the list (the shown space stays).
    const m = this.model(shownWorld(data, hiddenMachines()), collapsed, byPriority);
    const list = m.list;
    this.listed = m.listed;
    this.paneOf = m.paneOf;
    // Read once per draw, not once per row.
    this.machineIcons = shared(MACHINE_ICONS) ?? {};
    this.leadId = 0;
    const orderKey = m.order.join(" ");
    if (orderKey !== this.orderKey) { this.orderKey = orderKey; setAgentOrder(m.order); }
    this.takeGoto(m, collapsed, data.sp, cx);

    const listReorderOn = !byPriority && !this.showAccounts && !collapsed;
    const spaceByTabNow = new Map(data.sp.flatMap((s) => s.tabs.map((tb) => [tb.id, s])));
    const spaceByIdNow = new Map(data.sp.map((s) => [s.id, s]));
    const subDragMeta = (addr) => {
      const p = data.ps.find((x) => x.terminal === addr);
      const spObj = p ? spaceByTabNow.get(p.tab) : null;
      return {
        tab: p?.tab ?? null,
        space: spObj?.id ?? null,
        machine: spObj ? (spObj.machine ?? null) : machineOf(addr),
        paneCount: p ? (panesByTab.get(p.tab)?.length ?? 0) : 0,
        sub: true,
        pinned: false,
        listEnabled: listReorderOn,
      };
    };

    const withKids = (a) => {
      const subs = m.treeOf(a.address);
      const r = row(a, subs);
      if (this.folded.has(a.address)) return [r];
      return [r, ...subs.map((s) => this.subRow(t, s, shown, byPriority, data, subDragMeta(s.t.address)))];
    };

    // The fold chevron; folded, the count too, colored by the most urgent one.
    const fold = (a, subs) => this.foldButton(t, a.address, subs);

    const label = (a) => m.labelOf.get(a.address) ?? "";
    const detail = m.detail;

    const railRow = (address, index, status, activate) => h_flex()
      .id(`ag-${address}`)
      .h(26)
      .px(8)
      .flex_none()
      .items_center()
      .gap(4)
      .hover((s) => s.bg(t.hover))
      .on_click((_e, cx) => activate(cx))
      .on_mouse_down("right", (_e, cx) => this.openAgentMenu(address, cx, status === "asleep" ? { asleep: true } : null))
      .child(h_flex().flex_1().min_w(0).justify_end().text_color(t.muted)
        .child(index == null ? svg("mods/workspace-chrome/pin.svg").size(11) : String(index + 1)))
      .child(h_flex().w(14).flex_none().items_center().justify_center().child(this.status(t, { status }, true)));

    const row = (a, subs) => {
      const pic = icon(a.program, 16, t.foreground);
      const more = detail.get(a.address);
      // An agent on another machine (`vps/t7`) says which.
      const machine = machineOf(a.address);
      const lead = this.leadIcons(t, pic, machine);
      const when = a.plain ? 0 : this.since(a);
      const idle = a.status === "idle" && !a.focused;
      const isPinned = pinsHere()[a.address] != null;
      const picked = this.selected.has(a.address);
      // Under a space header the space goes without saying; an automatic tab number says nothing.
      // Without a space header above (priority, pinned) the row names its space.
      const full = byPriority || isPinned;
      // A row always leads with the agent's own name. Pinned and priority rows add their space after it, dimmed.
      const name = more ?? (/^\d+$/.test(label(a)) ? a.program?.name || label(a) : label(a));
      const where = full ? a.space_name : null;
      const rowMachine = spaceByIdNow.get(a.space)?.machine ?? machineOf(a.address);
      const rowDragMeta = {
        tab: a.tab,
        space: a.space,
        machine: rowMachine,
        paneCount: panesByTab.get(a.tab)?.length ?? 1,
        sub: false,
        pinned: Boolean(isPinned),
        listEnabled: listReorderOn && !isPinned,
      };
      const listDragging = VIEW_PRESS?.mode === "list";
      const overEdge = listDragging && !isPinned && VIEW_PRESS.over?.kind === "row" && VIEW_PRESS.over.address === a.address ? VIEW_PRESS.over.edge : null;
      return h_flex()
        .id(`ag-${a.address}`)
        .relative()
        .px(8)
        .mt(GROUP_GAP)
        .h(ROW_H)
        .flex_none()
        .rounded(8)
        .items_center()
        .gap(9)
        .when(a.focused || picked, (el) => el.bg(t.selected))
        .when(listDragging && VIEW_PRESS.address === a.address, (el) => el.opacity(0.5))
        .when(!listDragging, (el) => el.cursor_pointer())
        .hover((s) => s.bg(t.hover))
        .when(Boolean(overEdge), (el) => el.child(
          div().absolute().left(8).right(8).h(2).bg(t.accent)
            .when(overEdge === "top", (l) => l.top(0))
            .when(overEdge === "bottom", (l) => l.bottom(0))))
        // In the accounts view the time gives way to the account; it stays in the tooltip.
        .when(this.showAccounts && Boolean(when), (el) => el.tooltip(`${a.status} for ${duration(now - when)}`))
        .on_hover((on, cx) => this.hoverRow(a.address, on, cx))
        .on_mouse_move((e, cx) => {
          if (VIEW_PRESS?.mode !== "list") return;
          if (listReorderOn && !isPinned) {
            const edge = e.local_position.y < (e.bounds?.height ?? 30) / 2 ? "top" : "bottom";
            setListTarget({ kind: "row", address: a.address, tab: a.tab, space: a.space, machine: rowMachine, edge }, data.sp, cx);
          } else {
            setListTarget(null, data.sp, cx);
          }
        })
        .on_click((e, cx) => { viewDragEnd(cx); if (Date.now() - this.justDraggedAt < 200) return; if (!this.pick(a.address, e, cx)) run("pane.focus", { pane: a.pane }); })
        .on_mouse_down("left", (e) => viewPress(a.address, e, rowDragMeta))
        .on_mouse_down("right", (_e, cx) => { viewDragEnd(cx); this.openAgentMenu(a.address, cx); })
        .when(Boolean(lead), el => el.child(div().id(`agent-fold-${a.address}`)
          .when(subs.length > 0, el => el
            .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
            .on_click((_e, cx) => {
              cx.stop_propagation();
              this.folded.has(a.address) ? this.folded.delete(a.address) : this.folded.add(a.address);
              cx.notify();
            })).child(lead)))
        .child(h_flex().flex_1().flex_basis(NAME_BASIS).min_w(0).gap(5).items_center()
          .child(div().min_w(0).max_w(where ? 150 : 200).truncate().text_color(idle ? t.muted : t.foreground).child(name))
          .when(Boolean(where), el => el.child(div().flex_1().min_w(0).truncate().text_color(t.dim).child(`\u00b7 ${where}`)))
          // A switch or a restart under way, in words; the status column turns meanwhile.
          .when(Boolean(busyWord(a.address)), el => el.child(div().flex_none().text_size(11).text_color(t.dim).child(busyWord(a.address)))))
        // Under a machine heading, or with its icon, the machine goes without saying.
        .when(Boolean(machine) && !choiceOf(this.machineIcons, machine) && (!m.headed || isPinned || byPriority), el => el.child(div().flex_none().text_size(10).text_color(t.dim).child(machine)))
        .when(subs.length > 0, el => el.child(fold(a, subs)))
        // Fixed columns, so nothing moves when a time, a state or the view changes:
        // the account (accounts view) or the time, 26px, with the pin there while hovered...
        .child(this.showAccounts ? this.accountLabel(t, a.address)
          : this.timeColumn()
            .when(!picked && this.hovered === a.address, el => el.child(this.pinButton(t, a.address, isPinned)))
            .when(!picked && this.hovered !== a.address && Boolean(when), el => el.child(div().text_size(11).text_color(t.dim).child(duration(now - when)))))
        // ...then the status, 14px; a selected agent wears a check there.
        .child(busyWord(a.address)
          ? h_flex().w(14).flex_none().items_center().justify_center().child(svg("mods/workspace-chrome/spinner.svg").size(12).text_color(t.dim).spin(900))
          : this.statusCell(t, a.status, picked));
    };

    // A group's header (spaces.js groupHead); it folds the group. Folded, it
    // says how many and the most urgent state.
    const header = (g) => {
      const open = !this.folded.has(g.id);
      const top = groupTop(g);
      const total = groupTotal(g);
      const dropHere = VIEW_PRESS?.mode === "list" && Boolean(g.space) && VIEW_PRESS.over?.kind === "space" && VIEW_PRESS.over.space === g.space;
      return groupHead(t, {
        id: g.id, label: g.label, open,
        color: g.status ? statusColor(t, g.status) : t.dim,
        count: byPriority || !open ? total : null,
      })
        .when(VIEW_PRESS?.mode !== "list", (el) => el.cursor_pointer())
        .hover((s) => s.text_color(t.foreground))
        .when(dropHere, (el) => el.child(div().absolute().left(8).right(8).bottom(0).h(2).bg(t.accent)))
        .on_mouse_move((_e, cx) => {
          if (VIEW_PRESS?.mode !== "list") return;
          if (listReorderOn && g.space && g.info) {
            setListTarget({ kind: "space", space: g.space, machine: g.info.machine ?? null, edge: "first" }, data.sp, cx);
          } else {
            setListTarget(null, data.sp, cx);
          }
        })
        .on_click((_e, cx) => {
          if (Date.now() - this.justDraggedAt < 200) return;
          open ? this.folded.add(g.id) : this.folded.delete(g.id);
          cx.notify();
        })
        // A space's header: herdr's space menu on a right-click (rename, worktrees, close).
        .when(Boolean(g.info), (el) => el
          .on_mouse_down("right", (_e, cx) => { cx.stop_propagation(); viewDragEnd(cx); openSpaceMenu(g.space); }))
        // A space's own +: the start menu, with the new tab in this space.
        .when(!byPriority && Boolean(g.space), (el) => el.child(div().id(`${g.id}-new`).flex_none().px(4).rounded(4)
          .text_size(14).text_color(t.dim).cursor_pointer()
          .hover((s) => s.bg(t.hover).text_color(t.foreground))
          .tooltip(`New tab in ${g.label}`)
          .on_click((_e, cx) => {
            cx.stop_propagation();
            viewDragEnd(cx);
            openOverlay({ mod: "cswap-new-menu", kind: "popup", width: 300, height: 512, props: { space: g.space } });
          })
          .child("+")))
        .when(!open, (el) => el
          .when(!byPriority && top && top !== "idle", (el) => el.child(this.status(t, { status: top }, true)))
          .child(foldMark(t, open)));
    };
    // A group's rows; sleeping agents draw their sub-agent trees too.
    // A space with no rows gets a placeholder.
    // Where each tab sits in its space, so a row keeps its place whether its
    // agent is awake, asleep or closed from view. Waking must not move a row.
    const tabAt = new Map((data.sp ?? []).flatMap((sp) => (sp.tabs ?? []).map((tb, i) => [tb.id, i])));
    const at = (tab) => tabAt.get(tab) ?? Infinity;
    const kidsOf = (address) => this.folded.has(address) ? [] : m.treeOf(address).map((s) => this.subRow(t, s, shown, byPriority, data, subDragMeta(s.t.address)));
    const body = (g) => {
      const pinned = g.id === "pinned";
      const entries = [
        ...g.members.map((a) => ({ at: at(a.tab), rows: () => withKids(a) })),
        ...(g.sleepers ?? []).map((e) => ({ at: at(e.tab.id), rows: () => [
          this.sleepRow(t, e.k, {
            label: e.label,
            where: byPriority || pinned ? e.space.name : null,
            sp: data.sp,
            subs: m.treeOf(e.k.address),
            dragMeta: {
              tab: e.tab.id,
              space: e.space.id,
              machine: e.space.machine ?? null,
              paneCount: panesByTab.get(e.tab.id)?.length ?? 1,
              sub: false,
              pinned,
              listEnabled: listReorderOn && !pinned,
            },
          }),
          ...kidsOf(e.k.address),
        ] })),
        ...(g.tabs ?? []).map((p) => ({ at: at(p.tab.id), rows: () => [this.tabRow(t, p, byPriority)] })),
        ...(g.hidden ?? []).map((k) => ({ at: Infinity, rows: () => [
          this.hiddenRow(t, k, byPriority || pinned, data.sp, now, m.treeOf(k.address)),
          ...kidsOf(k.address),
        ] })),
        // A closed agent goes just before the tab that took its old place.
        ...(g.closed ?? []).map(({ c, index }) => ({ at: index - 0.5, rows: () => [
          this.closedRow(t, c, { where: byPriority ? placeNames(c.place).space : null, subs: m.closedTree(c.key) }),
          ...(this.folded.has(c.key) ? [] : m.closedTree(c.key).map(({ c: k, lines }) => this.closedRow(t, k, { lines }))),
        ] })),
      ];
      // The priority view orders by urgency; a space orders by its tabs.
      if (!byPriority) entries.sort((x, y) => x.at - y.at);
      const items = entries.flatMap((e) => e.rows());
      return items.length || !g.info ? items : [this.emptyRow(t, g, data.sp)];
    };
    // A machine's heading folds its whole section. Folded, it counts what its
    // groups hold and shows their most urgent state, as a folded group does.
    const machineRow = (g, gap, divider) => {
      const open = !this.folded.has(g.fold);
      const mine = m.groups.filter((x) => x.under === g.fold);
      const top = mine.reduce((s, x) => ((RANK[groupTop(x)] ?? 0) > (RANK[s] ?? 0) ? groupTop(x) : s), null);
      return v_flex().id(`wrap-${g.id}`).flex_none()
        .on_mouse_move((_e, cx) => { if (VIEW_PRESS?.mode === "list") setListTarget(null, data.sp, cx); })
        .child(machineHead(t, g.machine, {
          divider, gap, height: ROW_H,
          fold: {
            open,
            count: mine.reduce((n, x) => n + groupTotal(x), 0),
            mark: !open && top && top !== "idle" ? this.status(t, { status: top }, true) : null,
            toggle: (cx) => {
              if (Date.now() - this.justDraggedAt < 200) return;
              open ? this.folded.add(g.fold) : this.folded.delete(g.fold);
              cx.notify();
            },
          },
        }));
    };
    // One box per group (header and rows), so the Spaces popup can bring a
    // whole space into view; a group in a folded machine keeps an empty box,
    // so the boxes still match the groups. The space above each box comes
    // from what was drawn before it (decide.js gapAbove).
    let drawnLast = null;
    const railRows = () => {
      const { members, sleepers, hidden } = m.pinnedGroup;
      const awake = list.map((a, i) => railRow(a.address, i, a.status, () => run("pane.focus", { pane: a.pane })));
      const otherPins = [...sleepers.map((e) => e.k), ...hidden].map((k) => {
        const asleep = this.asleep.has(k.address);
        return railRow(k.address, null, asleep ? "asleep" : kidStatus(k, this.listed),
          (cx) => asleep ? this.wake(k.address, cx) : this.peek(k.address, cx));
      });
      return [...awake.slice(0, members.length), ...otherPins, ...awake.slice(members.length)];
    };
    const rows = collapsed ? railRows() : m.groups.map((g) => {
        if (g.machine) {
          const el = machineRow(g, gapAbove(drawnLast, "machine"), drawnLast !== null);
          drawnLast = "machine";
          return el;
        }
        if (g.under && this.folded.has(g.under)) return div().id(`group-${g.id}`).flex_none();
        const kind = this.folded.has(g.id) ? "folded" : "open";
        const el = v_flex().id(`group-${g.id}`).flex_none().mt(gapAbove(drawnLast, kind))
          .children([header(g), ...(kind === "open" ? body(g) : [])]);
        drawnLast = kind;
        return el;
      });

    const noDropCursor = VIEW_PRESS?.mode === "list" && (!VIEW_PRESS.canList || Boolean(VIEW_PRESS.rejected));
    const grabCursor = VIEW_PRESS?.mode === "list" && !noDropCursor;

    return v_flex()
      .id("ag-root")
      .when(noDropCursor, (el) => el.cursor_no_drop())
      .when(grabCursor, (el) => el.cursor_grabbing())
      .on_size_change((_size, cx) => {
        if (!this.sidebarWidthReady) return;
        const px = Math.round(find(layout(), "sidebar")?.size?.px ?? 0);
        if (px < 160 || px > 480 || px === this.lastSidebarPx) return;
        this.lastSidebarPx = px;
        cx.spawn(() => {
          if (Math.round(Number(shared("sidebar.width")) || 0) !== px) setShared("sidebar.width", px);
        });
      })
      .on_key_down((e, cx) => { if (e.key === "escape" && VIEW_PRESS) { viewDragEnd(cx); cx.stop_propagation(); } })
      .on_window_mouse_move((e, cx) => viewDragMove(e, cx))
      .on_window_mouse_up("left", (e, cx) => this.finishListDrag(e, cx))
      .on_mouse_down("right", (_e, cx) => viewDragEnd(cx))
      .size_full()
      .min_h(0)
      .bg(t.chrome)
      .text_size(13)
      .when(!collapsed, (el) =>
        el.child(
          h_flex()
            .on_mouse_move((_e, cx) => { if (VIEW_PRESS?.mode === "list") setListTarget(null, null, cx); })
            .px(16)
            .h(41)
            .pt(14)
            .pb(5)
            .flex_none()
            .items_center()
            .justify_between()
            .child(this.selected.size
              ? div().id("ag-selected").text_size(11.5).font_medium().text_color(t.foreground).cursor_pointer()
                  .tooltip("Clear the selection")
                  .on_click((_e, cx) => { this.selected.clear(); cx.notify(); })
                  .child(`${this.selected.size} selected \u00d7`)
              : div().text_size(11.5).font_medium().text_color(t.dim).child("Agents"))
            .child(
              h_flex()
                .gap(10)
                .items_center()
                .child(
                  div()
                    .id("ag-accounts")
                    .text_size(11)
                    .text_color(this.showAccounts ? t.foreground : t.dim)
                    .hover((s) => s.text_color(t.foreground))
                    .on_click((_e, cx) => this.toggleAccounts(cx))
                    .tooltip(this.showAccounts ? "Back to time and status" : "Show each agent's account")
                    .child(svg("mods/cswap-chrome/cswap.svg").size(14)),
                )
                .child(
                  div()
                    .id("ag-hidden")
                    .text_color(this.showHidden ? t.dim : t.foreground)
                    .hover((s) => s.text_color(t.foreground))
                    .on_click((_e, cx) => {
                      this.showHidden = !this.showHidden;
                      localStorage.setItem("showHidden", String(this.showHidden));
                      cx.notify();
                    })
                    .tooltip(this.showHidden ? "Leave hidden agents out of the list" : `Show hidden agents${m.hidden.length ? ` (${m.hidden.length})` : ""}`)
                    .child(svg(`mods/cswap-agents/${this.showHidden ? "eye" : "eye-off"}.svg`).size(14)),
                )
                .child(
                  div()
                    .id("ag-sort")
                    .text_size(11)
                    .text_color(t.dim)
                    .hover((s) => s.text_color(t.foreground))
                    .on_click(() => openOverlay({ mod: "cswap-agents", kind: "popup", width: 200, height: 140, props: { sortMenu: true } }))
                    .tooltip(`Sort agents: ${sort.label}`)
                    .child(svg(`mods/workspace-chrome/${sort.icon}.svg`).size(14)),
                ),
            ),
        ),
      )
      .when(!m.groups.some(groupTotal) && !collapsed, (el) =>
        el.child(div().px(12).text_size(12).text_color(t.dim).child("Nothing to list yet. Terminals show up here as they open, and agents once they report their status. Older versions and agents inside tmux may not.")),
      )
      .child(v_flex().id("ag-list").flex_1().min_h(0).px(collapsed ? 0 : 8).overflow_y_scrollbar().mode("always").track_scroll(this.scroll).children(rows))
      .when(collapsed, (el) =>
        el.child(
          h_flex()
            .h(28)
            .items_center()
            .justify_center()
            .child(
              div()
                .id("collapse")
                .text_size(13)
                .text_color(t.dim)
                .hover((s) => s.text_color(t.foreground))
                .on_click(toggleSidebar)
                .child("»"),
            ),
        ),
      );
  }
}

// ---- kept state --------------------------------------------------------------
// A Set saved in shared state on every change, so what is folded survives a
// reload of the mod and a restart of herdr. Changes come from clicks and jobs,
// never from render. It keeps at most 400 ids, the newest last.
class KeptSet extends Set {
  constructor(key) {
    super();
    this.key = key;
    this.sync();
  }
  // Take what another view wrote to the store since (a rename in the Machines panel).
  sync() {
    const stored = shared(this.key) ?? [];
    const sig = stored.join("\u0001");
    if (sig === this.storedSig) return;
    Set.prototype.clear.call(this);
    for (const id of stored) Set.prototype.add.call(this, id);
    this.storedSig = sig;
  }
  add(id) {
    if (this.has(id)) return this;
    Set.prototype.add.call(this, id);
    this.save();
    return this;
  }
  delete(id) {
    const had = Set.prototype.delete.call(this, id);
    if (had) this.save();
    return had;
  }
  save() {
    const list = [...this].slice(-400);
    setShared(this.key, list);
    this.storedSig = list.join("\u0001");
  }
}

// ---- list rhythm -------------------------------------------------------------
// The heights and gaps of rows and headers are in decide.js (SUB_H, ROW_H,
// GROUP_GAP, HEAD_GAP, SPACE_GAP and gapAbove), with the rules they follow.
// Tree lines start under the centre of the agent's 16 px icon (row padding 8).
const TREE_X = 16;
// A row too narrow for all it shows: the time and account columns shrink
// this many times faster than the name, which starts from NAME_BASIS px, so
// the name keeps a few letters until those columns are gone. The status pill
// never shrinks.
const NAME_BASIS = 32;
const COLUMN_SHRINK = 50;
// A level is as wide as the step from one icon's centre to the next one's:
// the elbow, a 2 px gap, and half the 14 px sub-agent icon.
const TREE_ELBOW = 7;
const TREE_GAP = 2;
const TREE_COL = TREE_ELBOW + TREE_GAP + 7;

// One column per level: each vertical sits under the icon one level up, and
// the last column bends into this row's icon.
function treeLines(t, lines) {
  const last = lines.length - 1;
  const W = 1.5;
  return lines.map((l, i) => {
    // Every stroke is a child placed from the column's left edge, so the
    // through line and each joint share one x. "│" and "├" run the whole
    // row, so the line is unbroken down a list of siblings; "└" stops at the
    // middle with a rounded bend; "├" adds a straight tick into the icon.
    const col = div().relative().self_start().mt(-4).flex_none()
      .h(SUB_H)
      .w(i === last ? TREE_ELBOW : TREE_COL)
      .when(i === last, (el) => el.mr(TREE_GAP));
    if (l === "\u2502") return col.child(div().absolute().top(0).left(0).w(W).h_full().bg(t.input));
    if (l === "\u251c") return col
      .child(div().absolute().top(0).left(0).w(W).h_full().bg(t.input))
      .child(div().absolute().top(17 - W).left(0).w_full().h(W).bg(t.input));
    if (l === "\u2514") return col.child(div().absolute().top(0).left(0).w_full().h(17)
      .border_l(W).border_b(W).rounded_bl(6).border_color(t.input));
    return col;
  });
}

// ---- cswap views (drag to reorder / move between spaces / split pane) ------

// A left press on a row, until it turns into a list drag, a pane drag, or ends.
let VIEW_PRESS = null;
// Distance (window px) before a press enters list-reorder or pane-drop drag.
const LIST_DRAG = 8;
const VIEW_DRAG = 12;

function viewPress(address, e, meta = null) {
  if (e?.modifiers?.control || e?.modifiers?.platform) { VIEW_PRESS = null; return; }
  const listEnabled = Boolean(meta?.listEnabled);
  const tab = meta?.tab ?? null;
  const paneCount = meta?.paneCount ?? 0;
  const sub = Boolean(meta?.sub);
  VIEW_PRESS = {
    address,
    x: e.position.x,
    y: e.position.y,
    tab,
    space: meta?.space ?? null,
    machine: meta?.machine ?? null,
    paneCount,
    sub,
    pinned: Boolean(meta?.pinned),
    listEnabled,
    // Only a row with its own tab (and if sub-agent, alone in it) can reorder as a tab.
    canList: Boolean(listEnabled && tab && (!sub || paneCount === 1)),
    mode: "pending",
    open: false,
    over: null,
    rejected: null,
  };
}

function sameListOver(a, b) {
  return a?.kind === b?.kind && a?.address === b?.address && a?.tab === b?.tab && a?.space === b?.space && a?.edge === b?.edge;
}

function setListTarget(target, sp, cx) {
  const press = VIEW_PRESS;
  if (!press || press.mode !== "list") return;
  let nextOver = null;
  let nextRej = null;
  if (!press.canList) {
    nextRej = "nosub";
  } else if (target) {
    if ((target.machine ?? null) !== (press.machine ?? null)) {
      nextRej = "machine";
    } else if (press.paneCount > 1 && target.space !== press.space) {
      nextRej = "split";
    } else if (target.kind === "row" && target.tab === press.tab) {
      nextOver = null;
    } else {
      let noop = false;
      if (target.space === press.space && sp) {
        const s = sp.find((x) => x.id === target.space);
        const fromIdx = s ? s.tabs.findIndex((tb) => tb.id === press.tab) : -1;
        let rawGap = 0;
        if (target.edge !== "first" && target.tab) {
          const tIdx = s ? s.tabs.findIndex((tb) => tb.id === target.tab) : -1;
          rawGap = tIdx >= 0 ? (target.edge === "bottom" ? tIdx + 1 : tIdx) : -1;
        }
        if (fromIdx >= 0 && rawGap >= 0) {
          const finalZero = fromIdx < rawGap ? rawGap - 1 : rawGap;
          if (finalZero === fromIdx) noop = true;
        }
      }
      if (!noop) nextOver = target;
    }
  }
  if (sameListOver(press.over, nextOver) && press.rejected === nextRej) return;
  press.over = nextOver;
  press.rejected = nextRej;
  if (cx) cx.notify();
}

// One gesture, two outcomes: inside the agents list reorders/moves between
// spaces; leaving the list horizontally after VIEW_DRAG px opens cswap-drop.
function viewDragMove(e, cx) {
  const press = VIEW_PRESS;
  if (!press) return;
  if (e.pressed_button !== "left") { viewDragEnd(cx); return; }
  if (press.open) return;
  const dist = Math.hypot(e.position.x - press.x, e.position.y - press.y);
  const b = e.bounds;
  const hasBounds = Boolean(b && b.width > 0 && b.height > 0);
  const insideX = hasBounds && e.position.x >= b.x && e.position.x <= b.x + b.width;
  if (!insideX) {
    if (dist < VIEW_DRAG || !hasBounds) return;
    const wasList = press.mode === "list";
    press.mode = "pane";
    press.over = null;
    press.rejected = null;
    press.open = true;
    if (wasList && cx) cx.notify();
    openOverlay({ mod: "cswap-pane", kind: "window", frame: "none", key: "cswap-drop", at: { x: 0, y: 0 }, width: 1, height: 1, props: { drop: press.address } });
    return;
  }
  const insideY = hasBounds && e.position.y >= b.y && e.position.y <= b.y + b.height;
  if (!insideY) {
    if (press.over || press.rejected) { press.over = null; press.rejected = null; if (cx) cx.notify(); }
    return;
  }
  if (press.mode === "pending" && press.listEnabled && dist >= LIST_DRAG) {
    press.mode = "list";
    if (cx) cx.notify();
  }
}

function viewDragEnd(cx = null) {
  const hadVisual = Boolean(VIEW_PRESS && VIEW_PRESS.mode === "list");
  VIEW_PRESS = null;
  if (hadVisual && cx) cx.notify();
}
