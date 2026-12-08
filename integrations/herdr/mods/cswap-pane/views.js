// cswap views: how an agent opens (side peek, center peek, full page), the
// splits you arrange by dragging, and where the panes are on screen.
//
// Every copy of cswap-pane shares this module: the pane headers, the drop
// overlay the agents list opens while you drag, and the side peek's bar. That
// is why all of it lives in one mod: the headers measure the panes, and the
// overlay reads those boxes without going through shared state.

import { panes, terminals, spaces, focused, layout, layoutOptions, settings, shared, setShared, run, hc, notify, openOverlay, closeOverlay } from "herdr";

// { modes: { address: "side" | "center" | "full" }, arranged: [entry] }.
// An entry: { tab, terminals, placed, beside, zone, at }: `placed` was put on
// the `zone` side of `beside` (or in its place, "center"), in tab `tab`.
export const VIEWS = "cswap.views";
// The agents list asks for a terminal to be opened: { terminal, id }.
export const OPEN = "cswap.views.open";
export const MODES = ["side", "center", "full"];
const LOG_MAX = 20;

// A job nobody took in time is dropped, never run late.
const STALE = 10000;
// A placement herdr has not finished by then has failed.
const PLACE_TIMEOUT = 8000;

const zoom = () => Number(settings()?.zoom) || 1;

function find(node, id) {
  if (node?.id === id) return node;
  for (const child of node?.children ?? []) {
    const found = find(child, id);
    if (found) return found;
  }
  return null;
}

const padOf = (node) => Array.isArray(node?.padding) ? node.padding[0] : (node?.padding ?? 0);
const shownNode = (node) => Boolean(node) && !node.hidden;

// The window's drawable size, in window px. Null without a window (a check).
function viewport() {
  try {
    const size = globalThis.window?.viewport_size?.();
    return size?.width > 0 && size?.height > 0 ? size : null;
  } catch {
    return null;
  }
}

// ---- Where the panes are ---------------------------------------------------

// Each pane header's box in window px, kept from its own pointer events.
// herdr gives no pane geometry, but a header spans its pane's width at its top.
const RECTS = new Map();

export function noteRect(pane, e) {
  const b = e?.bounds;
  const x = b?.x ?? (e.position.x - e.local_position.x);
  const y = b?.y ?? (e.position.y - e.local_position.y);
  const w = b?.width;
  if (!(w > 0)) return;
  const r = RECTS.get(pane);
  if (r && r.x === x && r.y === y && r.w === w) return;
  RECTS.set(pane, { x, y, w });
}

export function forgetRect(pane) {
  RECTS.delete(pane);
}

// The panes of the shown tab that are on screen: only the zoomed one when a
// pane is zoomed.
function shownPanes() {
  const tab = focused()?.tab;
  if (!tab) return [];
  const mine = panes().filter(p => p.tab === tab);
  const zoomed = mine.find(p => p.zoomed);
  return zoomed ? [zoomed] : mine;
}

// The bottom of the terminal area, in window px: the window's height less what
// the layout puts below the panes (the status row and the padding).
function areaBottom(height) {
  const root = layout();
  const status = find(root, "status");
  const below = (shownNode(status) ? status.size?.px ?? 0 : 0) + padOf(find(root, "work-body"));
  return height - below * zoom();
}

// The gap herdr leaves between panes, in window px.
function paneGap() {
  return (find(layout(), "main")?.content?.pane?.gap ?? 0) * zoom();
}

// Each shown pane's box: its header's left, top and width, down to the next
// header below it (less the gap) or to the bottom of the area. A pane whose
// header has not been measured yet is left out.
export function paneBoxes(height) {
  const list = shownPanes().map(p => ({ p, r: RECTS.get(p.pane) })).filter(x => x.r);
  if (!list.length) return [];
  const bottom = areaBottom(height);
  const gap = paneGap();
  return list.map(({ p, r }) => {
    const below = list
      .filter(o => o.r.y > r.y + 1 && o.r.x < r.x + r.w - 1 && o.r.x + o.r.w > r.x + 1)
      .map(o => o.r.y - gap);
    const end = below.length ? Math.min(...below) : bottom;
    return { pane: p, x: r.x, y: r.y, w: r.w, h: Math.max(0, end - r.y) };
  });
}

// The terminal area in window px, or null when it cannot be told. From the
// measured panes when there are any, else from the layout's own sizes.
export function areaRect() {
  const vp = viewport();
  if (!vp) return null;
  const bottom = areaBottom(vp.height);
  const boxes = paneBoxes(vp.height);
  if (boxes.length) {
    const x = Math.min(...boxes.map(b => b.x));
    const y = Math.min(...boxes.map(b => b.y));
    const right = Math.max(...boxes.map(b => b.x + b.w));
    return { x, y, w: right - x, h: bottom - y };
  }
  const root = layout();
  const z = zoom();
  const sidebar = find(root, "sidebar");
  const tabs = find(root, "tabs");
  const body = find(root, "work-body");
  const panel = find(root, "panel");
  const pad = padOf(body);
  const x = ((shownNode(sidebar) ? (sidebar.size?.px ?? 0) + (root?.divider?.width ?? 0) : 0) + pad) * z;
  const y = ((shownNode(tabs) ? tabs.size?.px ?? 0 : 0) + pad) * z;
  const right = vp.width - (pad + (shownNode(panel) ? (panel.size?.px ?? 0) + (body?.gap ?? 0) : 0)) * z;
  if (right <= x || bottom <= y) return null;
  return { x, y, w: right - x, h: bottom - y };
}

// ---- Drop zones (9.1, 9.2) -------------------------------------------------

const EDGE = 0.28;
const WORDS = { left: "Split left", right: "Split right", top: "Split above", bottom: "Split below", center: "Replace" };

// Where a drop at `pt` (window px) would put `terminal`: the pane under the
// pointer, the side (an edge splits, the center replaces) and the box it will
// take. Null outside the panes, and over the pane that shows it already.
export function zoneAt(pt, height, terminal) {
  const box = paneBoxes(viewport()?.height ?? height).find(b => pt.x >= b.x && pt.x < b.x + b.w && pt.y >= b.y && pt.y < b.y + b.h);
  if (!box || box.w < 1 || box.h < 1) return null;
  if (box.pane.terminal === terminal) return null;
  const fx = (pt.x - box.x) / box.w;
  const fy = (pt.y - box.y) / box.h;
  const near = [["left", fx], ["right", 1 - fx], ["top", fy], ["bottom", 1 - fy]].sort((a, b) => a[1] - b[1])[0];
  // Only an agent's pane is replaced: a shell or a panel in its place would
  // have nowhere to go, so the middle of one splits too.
  const replaceable = Boolean(box.pane.terminal && box.pane.program?.agent);
  const side = near[1] < EDGE || !replaceable ? near[0] : "center";
  const half = { left: [0, 0, 0.5, 1], right: [0.5, 0, 0.5, 1], top: [0, 0, 1, 0.5], bottom: [0, 0.5, 1, 0.5], center: [0, 0, 1, 1] }[side];
  return {
    pane: box.pane.pane,
    side,
    word: WORDS[side],
    rect: { x: box.x + box.w * half[0], y: box.y + box.h * half[1], w: box.w * half[2], h: box.h * half[3] },
  };
}

// ---- View modes (9.4, 9.5) -------------------------------------------------

// A sub-agent is one whose parent still runs; it lives under that parent.
export function isSub(address, all = terminals()) {
  const k = all.find(x => x.address === address);
  return Boolean(k?.parent && all.some(p => p.address === k.parent && p.state === "live"));
}

// How a terminal opens when it has no pane: its own choice, else the layout's
// default for agents or for sub-agents (Settings > Look).
export function modeOf(address) {
  const own = shared(VIEWS)?.modes?.[address];
  if (MODES.includes(own)) return own;
  const sub = isSub(address);
  const chosen = layoutOptions()[sub ? "subagents_open_as" : "agents_open_as"];
  return MODES.includes(chosen) ? chosen : sub ? "center" : "full";
}

function saveViews(change) {
  const v = shared(VIEWS) ?? {};
  const next = { modes: { ...(v.modes ?? {}) }, arranged: [...(v.arranged ?? [])] };
  change(next);
  // Nothing outlives its terminal.
  const live = new Set(terminals().filter(k => k.state === "live").map(k => k.address));
  if (live.size) {
    for (const a of Object.keys(next.modes)) if (!live.has(a)) delete next.modes[a];
    next.arranged = next.arranged.filter(e => live.has(e.placed));
  }
  next.arranged = next.arranged.slice(-LOG_MAX);
  setShared(VIEWS, next);
}

// Choosing a mode is choosing how it opens from now on, so it also leaves any
// split it was arranged in.
export function setMode(address, mode) {
  if (!MODES.includes(mode)) throw new Error(`Unknown view mode: ${mode}`);
  saveViews(v => {
    v.modes[address] = mode;
    v.arranged = v.arranged.filter(e => e.placed !== address);
  });
}

// The split a terminal was last arranged in, if the agent it was put beside
// still has a pane. A replace is not reopened: the one replaced is hidden.
function arrangedFor(address) {
  const log = shared(VIEWS)?.arranged ?? [];
  for (let i = log.length - 1; i >= 0; i--) {
    const e = log[i];
    if (e.placed !== address || e.zone === "center") continue;
    const beside = panes().find(p => p.terminal === e.beside);
    return beside ? { pane: beside.pane, zone: e.zone } : null;
  }
  return null;
}

// True when a pane is the last one of its space: taking it away closes the space.
export function onlyPane(p) {
  const space = spaces().find(s => s.tabs.some(t => t.id === p.tab));
  return (space?.tabs.length ?? 0) <= 1 && panes().filter(x => x.tab === p.tab).length <= 1;
}

// Take a terminal out of its pane; it keeps running. herdr's park turns keep
// off, so a top-level agent gets it back: it then comes back after herdr
// stops, as one with a pane does. A sub-agent goes back under its parent.
export function leavePane(address, cx) {
  const top = !isSub(address);
  run("terminal.park", { terminal: address });
  if (top) cx.spawn(async () => { await hc(["keep", address]); });
}

// A pane-less terminal as a tab of its own: in the space it was last shown
// in, else the shown one, on its own machine.
export function keepAsTab(address) {
  const k = terminals().find(x => x.address === address);
  const machine = address.includes("/") ? address.split("/")[0] : null;
  const all = spaces().filter(s => (s.machine ?? null) === machine);
  const where = (k?.labels?.where ?? "").split(" / ")[0];
  const space = (where && all.find(s => s.name === where)) || all.find(s => s.active) || all[0];
  if (space && !space.active) run("space.select", { id: space.id });
  run("terminal.keep", { terminal: address, place: "tab" });
}

// ---- Side peek ---------------------------------------------------------------

// One side peek at a time: a window over the right of the terminal area, with
// a bar (this mod, props.peekBar) over the terminal.
let SIDE = null;

export function closeSide(overlay) {
  if (overlay && SIDE?.overlay !== overlay) { closeOverlay(overlay); return; }
  if (SIDE) closeOverlay(SIDE.overlay);
  SIDE = null;
}

export function sideTerminal() {
  return SIDE?.terminal ?? null;
}

export function openSide(terminal) {
  const area = areaRect();
  // Nowhere to put it beside: over the panes instead.
  if (!area) { run("terminal.peek", { terminal }); return; }
  closeSide();
  const z = zoom();
  const w = Math.min(area.w, Math.max(420 * z, area.w * 0.42));
  const overlay = openOverlay({
    kind: "window",
    at: { x: Math.round(area.x + area.w - w), y: Math.round(area.y) },
    width: Math.round(w / z),
    height: Math.round(area.h / z),
    layout: {
      type: "column",
      children: [
        { type: "block", size: { px: 30 }, content: { mod: "cswap-pane", props: { peekBar: terminal } } },
        { type: "block", content: { terminal } },
      ],
    },
  });
  SIDE = { overlay, terminal };
}

// ---- Opening a terminal (9.3, 9.5) -------------------------------------------

// A terminal with a pane shows that pane, with whatever split it is in. One
// without goes back into the split it was arranged in, or else opens the way
// its mode says.
export function openView(address, cx) {
  const pane = panes().find(p => p.terminal === address);
  if (pane) { run("pane.focus", { pane: pane.pane }); return; }
  const back = arrangedFor(address);
  if (back) { place(address, back.pane, back.zone, cx); return; }
  const mode = modeOf(address);
  if (mode === "side") openSide(address);
  else if (mode === "center") run("terminal.peek", { terminal: address });
  else keepAsTab(address);
}

// ---- Placing a terminal beside a pane (9.1, 9.3) -----------------------------

// One placement at a time, as a small state machine, because herdr applies
// some of these commands later (a pane appears after the core replies):
//   free     its old pane, if it has one, is let go;
//   place    with no pane, it is kept right of or below the target;
//   arrange  once its pane is in the target's tab: a swap for left and top,
//            or the target hidden for a replace; then the split is logged.
// `advance` makes every move; the pane headers call it again on each change.
let JOB = null;

export function place(terminal, targetPane, zone, cx) {
  const target = panes().find(p => p.pane === targetPane);
  if (!target || target.terminal === terminal) return;
  JOB = { terminal, target: targetPane, beside: target.terminal, zone, step: "free", at: Date.now() };
  advance(cx);
}

export function placing() {
  return JOB !== null;
}

export function advance(cx) {
  for (let moves = 0; JOB && moves < 4; moves++) {
    const job = JOB;
    const age = Date.now() - job.at;
    if (age > PLACE_TIMEOUT) {
      JOB = null;
      // Said only while it is still news.
      if (age < 3 * PLACE_TIMEOUT) notify({ title: `${job.terminal} was not placed`, body: "herdr did not finish in time. Try the drag again.", level: "warning" });
      return;
    }
    const all = panes();
    const own = all.find(p => p.terminal === job.terminal);
    const target = all.find(p => p.pane === job.target);
    if (!target) {
      JOB = null;
      notify({ title: `${job.terminal} was not placed`, body: "The pane it was dropped on is gone.", level: "warning" });
      return;
    }
    if (job.step === "free") {
      if (own) run("terminal.park", { terminal: job.terminal });
      job.step = "place";
      continue;
    }
    if (job.step === "place") {
      if (own) return; // still leaving its old pane
      run("pane.focus", { pane: job.target });
      run("terminal.keep", { terminal: job.terminal, place: job.zone === "top" || job.zone === "bottom" ? "down" : "right" });
      job.step = "arrange";
      continue;
    }
    if (job.step === "arrange") {
      if (!own || own.tab !== target.tab) return; // its pane is not there yet
      if (job.zone === "left" || job.zone === "top") run("pane.swap", { pane: own.pane, target: job.target });
      if (job.zone === "center" && target.terminal) leavePane(target.terminal, cx);
      JOB = null;
      saveViews(v => {
        v.arranged.push({
          tab: target.tab,
          terminals: panes().filter(p => p.tab === target.tab && p.terminal).map(p => p.terminal),
          placed: job.terminal,
          beside: job.beside,
          zone: job.zone,
          at: Date.now(),
        });
      });
      return;
    }
    throw new Error(`Unknown placement step: ${job.step}`);
  }
}

// ---- Jobs, picked up by whichever pane header renders first ------------------

let TAKEN = 0;
let SCHEDULED = false;

// Called from every pane header's render. It only looks; the work runs in a
// task, outside render, once per change.
export function tick(cx) {
  const job = shared(OPEN);
  if (job?.terminal && job.id > TAKEN) {
    TAKEN = job.id;
    cx.spawn(async (cx) => {
      setShared(OPEN, null);
      if (Date.now() - job.id <= STALE) openView(job.terminal, cx);
    });
  }
  if (JOB && !SCHEDULED) {
    SCHEDULED = true;
    cx.spawn(async (cx) => {
      SCHEDULED = false;
      advance(cx);
    });
  }
}
