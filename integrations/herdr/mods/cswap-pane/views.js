// cswap views: how an agent opens (side peek, center peek, full page), where
// the panes are on screen, and hand-off of park/placement jobs to cswap-agents
// (the sidebar list, which lives for the whole session).
//
// Every copy of cswap-pane shares this module: the pane headers, the drop
// overlay the agents list opens while you drag, and the side peek's bar.

import { panes, terminals, spaces, focused, layout, layoutOptions, settings, shared, setShared, run, notify, openOverlay, closeOverlay } from "herdr";

// { modes: { address: "side" | "center" | "full" }, arranged: [entry], side: address | null, sideOverlay: id | null, sideRect: rect | null }.
export const VIEWS = "cswap.views";
// The agents list asks a mounted pane header to open a side peek: { terminal, id }.
export const OPEN = "cswap.views.open";
// Park / placement / keep-as-tab jobs handled by cswap-agents (long-lived):
//   { id, kind: "place", terminal, target, beside, zone }
//   { id, kind: "park", terminal, peek? }
//   { id, kind: "tab", terminal }
export const PLACE = "cswap.place";
export const ASLEEP = "cswap.asleep";
export const WAKING = "cswap.waking";
export const MODES = ["side", "center", "full"];

const STALE = 10000;
const LOG_MAX = 20;
const ARRANGED_VER = 2;

const zoom = () => Number(settings()?.zoom) || 1;

export function nextId(prev) {
  return Math.max(Date.now(), (prev?.id ?? 0) + 1);
}

function find(node, id) {
  if (node?.id === id) return node;
  for (const child of node?.children ?? []) {
    const found = find(child, id);
    if (found) return found;
  }
  return null;
}

// Match the first visible tab frame, including the active child of a stack.
export function paneFrame(node) {
  if (!node || node.hidden) return null;
  if (node.content?.tab && node.content.pane) return node.content.pane;
  let children = node.children ?? [];
  if (node.type === "stack") {
    const visible = children.filter(child => !child.hidden);
    children = [visible.find(child => child.id === node.active) ?? visible[0]];
  }
  for (const child of children) {
    const frame = paneFrame(child);
    if (frame) return frame;
  }
  return null;
}

const padOf = (node) => Array.isArray(node?.padding) ? node.padding[0] : (node?.padding ?? 0);
const shownNode = (node) => Boolean(node) && !node.hidden;

// The window's drawable size, in window px. Cached when read from render,
// since ambient `window.viewport_size()` is only guaranteed inside render.
let LAST_VP = null;
export function viewport() {
  try {
    const size = globalThis.window?.viewport_size?.();
    if (size?.width > 0 && size?.height > 0) {
      LAST_VP = { width: size.width, height: size.height };
      return LAST_VP;
    }
  } catch { /* fall back to last size seen in render */ }
  return LAST_VP;
}

// ---- Where the panes are ---------------------------------------------------

// Each pane header's box in window px, kept from its own pointer events.
// herdr gives no pane geometry, but a header spans its pane's width at its
// top or bottom edge.
const RECTS = new Map();

export function noteRect(pane, e) {
  const b = e?.bounds;
  const x = b?.x ?? (e.position.x - e.local_position.x);
  const y = b?.y ?? (e.position.y - e.local_position.y);
  const w = b?.width;
  const h = b?.height ?? 30 * zoom();
  if (!(w > 0)) return;
  const at = Date.now();
  const r = RECTS.get(pane);
  if (r && r.x === x && r.y === y && r.w === w && r.h === h) { r.at = at; return; }
  RECTS.set(pane, { x, y, w, h, at });
}

// If a header's laid-out width changed without a pointer move (e.g. keyboard
// panel toggle or window resize), drop stale boxes so areaRect falls back to
// live layout sizes until the next pointer move re-measures the headers.
export function noteSize(pane, size) {
  const r = RECTS.get(pane);
  if (r && size?.width > 0 && Math.abs(r.w - size.width) > 1) RECTS.clear();
}

export function forgetRect(pane) {
  RECTS.delete(pane);
}

export function pruneRects(ps = panes()) {
  const live = new Set(ps.map(p => p.pane));
  for (const pane of RECTS.keys()) if (!live.has(pane)) RECTS.delete(pane);
}

// The panes of the shown tab that are on screen: only the zoomed one when a
// pane is zoomed.
function shownPanes(ps = panes()) {
  const tab = focused()?.tab;
  if (!tab) return [];
  const mine = ps.filter(p => p.tab === tab);
  const zoomed = mine.find(p => p.zoomed);
  return zoomed ? [zoomed] : mine;
}

// The top and bottom of the terminal area, in window px.
function areaTop(root = layout()) {
  const tabs = find(root, "tabs");
  const above = (shownNode(tabs) ? tabs.size?.px ?? 0 : 0) + padOf(find(root, "work-body"));
  return above * zoom();
}

function areaBottom(height, root = layout()) {
  const status = find(root, "status");
  const below = (shownNode(status) ? status.size?.px ?? 0 : 0) + padOf(find(root, "work-body"));
  return height - below * zoom();
}

function paneGap(root = layout()) {
  return (paneFrame(root)?.gap ?? 0) * zoom();
}

// Each shown pane's box: for top headers, down to the next header below or
// areaBottom; for bottom headers, up to the next header above or areaTop.
// When minAt > 0, only headers measured at or after minAt (this drag) count.
export function paneBoxes(height, ps = panes(), minAt = 0) {
  const list = shownPanes(ps)
    .map(p => ({ p, r: RECTS.get(p.pane) }))
    .filter(x => x.r && (!minAt || x.r.at >= minAt));
  if (!list.length) return [];
  const root = layout();
  const gap = paneGap(root);
  const bottomHeader = paneFrame(root)?.header?.position === "bottom";
  if (bottomHeader) {
    const topEdge = areaTop(root);
    return list.map(({ p, r }) => {
      const end = r.y + r.h;
      const above = list
        .filter(o => o.r.y + o.r.h < r.y - 1 && o.r.x < r.x + r.w - 1 && o.r.x + o.r.w > r.x + 1)
        .map(o => o.r.y + o.r.h + gap);
      const start = above.length ? Math.max(...above) : topEdge;
      return { pane: p, x: r.x, y: start, w: r.w, h: Math.max(0, end - start) };
    });
  }
  const bottom = areaBottom(height, root);
  return list.map(({ p, r }) => {
    const below = list
      .filter(o => o.r.y > r.y + 1 && o.r.x < r.x + r.w - 1 && o.r.x + o.r.w > r.x + 1)
      .map(o => o.r.y - gap);
    const end = below.length ? Math.min(...below) : bottom;
    return { pane: p, x: r.x, y: r.y, w: r.w, h: Math.max(0, end - r.y) };
  });
}

// The live panes area from the layout tree alone (excludes sidebar, top bar,
// right panel, status bar and work-body padding). Used to fence drop zones so
// a pointer over chrome or the sidebar never maps onto a pane.
export function layoutArea(vp = viewport(), root = layout()) {
  if (!vp || !(vp.width > 0) || !(vp.height > 0)) return null;
  const z = zoom();
  const sidebar = find(root, "sidebar");
  const tabs = find(root, "tabs");
  const body = find(root, "work-body");
  const panel = find(root, "panel");
  const pad = padOf(body);
  const x = ((shownNode(sidebar) ? (sidebar.size?.px ?? 0) + (root?.divider?.width ?? 0) : 0) + pad) * z;
  const y = ((shownNode(tabs) ? tabs.size?.px ?? 0 : 0) + pad) * z;
  const right = vp.width - (pad + (shownNode(panel) ? (panel.size?.px ?? 0) + (body?.gap ?? 0) : 0)) * z;
  const bottom = areaBottom(vp.height, root);
  if (right <= x || bottom <= y) return null;
  return { x, y, w: right - x, h: bottom - y };
}

// The terminal area in window px, or null when it cannot be told. From the
// measured panes when there are any, else from the layout's own sizes.
export function areaRect(ps = panes()) {
  const vp = viewport();
  if (!vp) return null;
  const root = layout();
  const bottom = areaBottom(vp.height, root);
  const boxes = paneBoxes(vp.height, ps);
  if (boxes.length) {
    const x = Math.min(...boxes.map(b => b.x));
    const y = Math.min(...boxes.map(b => b.y));
    const right = Math.max(...boxes.map(b => b.x + b.w));
    const end = Math.max(bottom, ...boxes.map(b => b.y + b.h));
    if (right > x && end > y) return { x, y, w: right - x, h: end - y };
  }
  return layoutArea(vp, root);
}

// ---- Drop zones (9.1, 9.2) -------------------------------------------------

const EDGE = 0.28;
const WORDS = { left: "Split left", right: "Split right", top: "Split above", bottom: "Split below", center: "Replace" };

export function isAsleep(address, all = terminals()) {
  if (!address) return false;
  return Boolean(all.find(x => x.address === address)?.labels?.[ASLEEP]);
}

export function isWaking(address) {
  if (!address) return false;
  const list = shared(WAKING);
  return Array.isArray(list) && list.includes(address);
}

// True when `address` has any live descendant terminal (walking through exited parents).
export function hasLiveDescendants(address, all = terminals()) {
  if (!address) return false;
  const kidsOf = new Map();
  for (const k of all) {
    if (!k.parent) continue;
    if (!kidsOf.has(k.parent)) kidsOf.set(k.parent, []);
    kidsOf.get(k.parent).push(k);
  }
  const stack = [...(kidsOf.get(address) ?? [])];
  const seen = new Set([address]);
  while (stack.length) {
    const k = stack.pop();
    if (seen.has(k.address)) continue;
    seen.add(k.address);
    if (k.state === "live") return true;
    for (const child of kidsOf.get(k.address) ?? []) stack.push(child);
  }
  return false;
}

const inRect = (pt, r) => Boolean(r && pt.x >= r.x && pt.x < r.x + r.w && pt.y >= r.y && pt.y < r.y + r.h);

// Where a drop at `pt` (window px) would put `terminal`: the pane under the
// pointer, the side (an edge splits, the center replaces) and the box it will
// take. Null outside the panes area, over any overlay, when no pane header was
// measured in this drag (`minAt`), and over the pane that shows it already.
export function zoneAt(pt, height, terminal, minAt = 0) {
  const vp = viewport();
  const h = height > 0 ? height : (vp?.height ?? 0);
  if (!(h > 0)) return null;
  const area = layoutArea(vp ? { width: vp.width, height: h } : null);
  if (!area || !inRect(pt, area)) return null;
  const sideRect = SIDE?.rect ?? (shared(VIEWS)?.side ? shared(VIEWS)?.sideRect : null);
  if (sideRect && inRect(pt, sideRect)) return null;
  // A center peek or other overlay terminal focused over the panes blocks drops.
  const f = focused();
  if (f && f.pane == null && f.terminal && !SIDE && !shared(VIEWS)?.side) return null;
  const ps = panes();
  const box = paneBoxes(h, ps, minAt).find(b => inRect(pt, b));
  if (!box || box.w < 1 || box.h < 1) return null;
  if (box.pane.terminal === terminal) return null;
  const fx = (pt.x - box.x) / box.w;
  const fy = (pt.y - box.y) / box.h;
  const near = [["left", fx], ["right", 1 - fx], ["top", fy], ["bottom", 1 - fy]].sort((a, b) => a[1] - b[1])[0];
  // Only an agent's pane (awake, asleep or waking) is replaced: a shell or a
  // panel would have nowhere to go, so the middle of one splits too.
  const replaceable = Boolean(box.pane.terminal && (box.pane.program?.agent || isAsleep(box.pane.terminal) || isWaking(box.pane.terminal)));
  const side = near[1] < EDGE || !replaceable ? near[0] : "center";
  const half = { left: [0, 0, 0.5, 1], right: [0.5, 0, 0.5, 1], top: [0, 0, 1, 0.5], bottom: [0, 0.5, 1, 0.5], center: [0, 0, 1, 1] }[side];
  return {
    pane: box.pane.pane,
    terminal: box.pane.terminal,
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
export function modeOf(address, all = terminals()) {
  const own = shared(VIEWS)?.modes?.[address];
  if (MODES.includes(own)) return own;
  const sub = isSub(address, all);
  const chosen = layoutOptions()[sub ? "subagents_open_as" : "agents_open_as"];
  return MODES.includes(chosen) ? chosen : sub ? "center" : "full";
}

function saveViews(change) {
  const v = shared(VIEWS) ?? {};
  const next = {
    modes: { ...(v.modes ?? {}) },
    arranged: [...(v.arranged ?? [])],
    side: v.side ?? null,
    sideOverlay: v.sideOverlay ?? null,
    sideRect: v.sideRect ?? null,
  };
  change(next);
  next.arranged = next.arranged.filter(e => e?.v >= ARRANGED_VER);
  // Nothing outlives its terminal.
  const live = new Set(terminals().filter(k => k.state === "live").map(k => k.address));
  if (live.size) {
    for (const a of Object.keys(next.modes)) if (!live.has(a)) delete next.modes[a];
    next.arranged = next.arranged.filter(e => live.has(e.placed));
    if (next.side && !live.has(next.side)) { next.side = null; next.sideOverlay = null; next.sideRect = null; }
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

// True when a pane is the last one of its space: taking it away closes the space.
export function onlyPane(p, ps = panes(), sp = spaces()) {
  const space = sp.find(s => s.tabs.some(t => t.id === p.tab));
  return (space?.tabs.length ?? 0) <= 1 && ps.filter(x => x.tab === p.tab).length <= 1;
}

// Hand park + `hc keep` (and an optional peek to open after parking) to
// cswap-agents (the list, which outlives this pane).
export function requestPark(address, peek = null) {
  setShared(PLACE, { id: nextId(shared(PLACE)), kind: "park", terminal: address, peek });
}

// Hand a drop placement to cswap-agents (the list, which outlives the overlay and panes).
export function requestPlace(terminal, target, beside, zone) {
  setShared(PLACE, { id: nextId(shared(PLACE)), kind: "place", terminal, target, beside, zone });
}

// Hand a "full page / new tab" request to cswap-agents (long-lived) so the
// terminal's name travels to the new tab after terminal.keep finishes.
export function keepAsTab(address) {
  if (SIDE?.terminal === address || shared(VIEWS)?.side === address) closeSide();
  setShared(PLACE, { id: nextId(shared(PLACE)), kind: "tab", terminal: address });
}

// ---- Side peek ---------------------------------------------------------------

// One side peek at a time: a window over the right of the terminal area, with
// a bar (this mod, props.peekBar) over the terminal. SIDE tracks only a live
// window in this session; never trust a persisted shared `.side` without one.
let SIDE = null;

export function noteSide(terminal, overlay) {
  const rect = SIDE?.overlay === overlay ? SIDE.rect : (shared(VIEWS)?.sideOverlay === overlay ? shared(VIEWS)?.sideRect ?? null : null);
  SIDE = { overlay, terminal, rect };
}

export function noteSideBar(e) {
  if (!SIDE) return;
  const b = e?.bounds;
  if (!b || !(b.width > 0)) return;
  const h = SIDE.rect?.h ?? layoutArea()?.h ?? 0;
  SIDE.rect = { x: b.x, y: b.y, w: b.width, h: h > 0 ? h : b.height };
}

export function closeSide(overlay) {
  const cur = shared(VIEWS);
  const target = overlay ?? SIDE?.overlay ?? cur?.sideOverlay;
  if (target) closeOverlay(target);
  if (!overlay || SIDE?.overlay === overlay) SIDE = null;
  if (cur?.side || cur?.sideOverlay || cur?.sideRect) {
    if (!overlay || cur.sideOverlay === overlay) {
      saveViews(v => { v.side = null; v.sideOverlay = null; v.sideRect = null; });
    }
  }
}

// Called when a side-peek bar unmounts (terminal exit, layout switch, close).
export function forgetSide(terminal, overlay) {
  if (SIDE && (SIDE.overlay === overlay || SIDE.terminal === terminal)) SIDE = null;
  const cur = shared(VIEWS);
  if (cur?.side === terminal || (overlay && cur?.sideOverlay === overlay)) {
    saveViews(v => { v.side = null; v.sideOverlay = null; v.sideRect = null; });
  }
}

export function openSide(terminal) {
  // Only focus in place if this session actually has an open side-peek window for it.
  if (SIDE?.terminal === terminal) {
    run("pane.focus", { terminal });
    return;
  }
  const area = areaRect();
  // Nowhere to put it beside: over the panes instead.
  if (!area) { run("terminal.peek", { terminal }); return; }
  closeSide();
  const z = zoom();
  const w = Math.min(area.w, Math.max(420 * z, area.w * 0.42));
  const rect = { x: Math.round(area.x + area.w - w), y: Math.round(area.y), w: Math.round(w), h: Math.round(area.h) };
  const overlay = openOverlay({
    kind: "window",
    at: { x: rect.x, y: rect.y },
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
  SIDE = { overlay, terminal, rect };
  saveViews(v => { v.side = terminal; v.sideOverlay = overlay; v.sideRect = rect; });
  // A window overlay does not take keyboard focus on its own; focus its terminal.
  run("pane.focus", { terminal });
}

// ---- Side-peek open requests from cswap-agents ------------------------------

let TAKEN_OPEN = 0;

// Called from pane headers' render; only checks the job id and spawns the
// work outside render. If no header is mounted, cswap-agents handles it itself
// after 300 ms.
export function takeSideOpen(cx) {
  const job = shared(OPEN);
  if (!job?.terminal || !(job.id > TAKEN_OPEN)) return;
  TAKEN_OPEN = job.id;
  cx.spawn(async () => {
    if (shared(OPEN)?.id === job.id) setShared(OPEN, null);
    if (Date.now() - job.id <= STALE) openSide(job.terminal);
  });
}
