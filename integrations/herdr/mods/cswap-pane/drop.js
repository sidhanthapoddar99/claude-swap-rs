// The drop overlay: a clear window over the whole herdr window while an agent
// row is dragged from the agents list. It shows where the agent will go (the
// half of a pane for an edge, the whole pane for a replace) and hands the
// placement to cswap-agents on release.
//
// It never stays: it closes on release, on a move with the button up (a
// release outside the window), and on a press.

import { div } from "gpui-kit";
import { props, closeOverlay, settings } from "herdr";
import { zoneAt, requestPlace, pruneRects, viewport } from "./views.js";

const zoom = () => Number(settings()?.zoom) || 1;
const INSET = 4;
const MOTION = { duration: 110, easing: "ease-out" };

export function initDrop(view) {
  pruneRects();
  view.dragStart = Date.now();
  view.moved = false;
  view.zone = null;
  view.shown = null; // the last zone shown, kept while the preview fades out
  view.animate = false; // slide between targets, but snap on first appearance
  view.origin = { x: 0, y: 0 };
  view.closed = false;
}

function close(view) {
  if (view.closed) return;
  view.closed = true;
  closeOverlay(props().overlay);
}

function same(a, b) {
  return a?.pane === b?.pane && a?.side === b?.side;
}

function moved(view, e, cx) {
  if (view.closed) return;
  if (e.pressed_button !== "left") { close(view); return; }
  if (e.bounds) view.origin = { x: e.bounds.x, y: e.bounds.y };
  view.moved = true;
  // Use the window's viewport height, never this 1x1 overlay's own bounds.
  const height = viewport()?.height ?? 0;
  const zone = zoneAt(e.position, height, props().drop, view.dragStart);
  if (same(zone, view.zone)) return;
  const prev = view.zone;
  view.zone = zone;
  // Slide when moving between two active zones; snap immediately on first entry
  // or when re-entering from outside so it never flies in from (0, 0).
  view.animate = Boolean(prev && zone);
  if (zone) view.shown = zone;
  cx.notify();
}

function released(view, e) {
  if (view.closed) return;
  // Never place if no drag move was seen while this overlay was open.
  if (!view.moved) { close(view); return; }
  // Where the release is, not where the last move was: outside cancels.
  const height = viewport()?.height ?? 0;
  const zone = zoneAt(e.position, height, props().drop, view.dragStart);
  const terminal = props().drop;
  if (zone) requestPlace(terminal, zone.pane, zone.terminal, zone.side);
  close(view);
}

export function renderDrop(view, t) {
  const z = zoom();
  const s = view.shown;
  const r = s?.rect;
  const box = r
    ? { left: (r.x - view.origin.x) / z + INSET, top: (r.y - view.origin.y) / z + INSET, w: Math.max(0, r.w / z - 2 * INSET), h: Math.max(0, r.h / z - 2 * INSET) }
    : null;
  return div()
    .id("cswap-drop")
    .size_full()
    .relative()
    .cursor_grabbing()
    .on_key_down((e, cx) => { if (e.key === "escape") { close(view); cx.stop_propagation(); } })
    .on_window_mouse_move((e, cx) => moved(view, e, cx))
    .on_window_mouse_up("left", (e) => released(view, e))
    .on_mouse_down("left", (_e, cx) => { cx.stop_propagation(); close(view); })
    .when(Boolean(box), el => el.child(div()
      .id("cswap-drop-preview")
      .absolute()
      .left(box.left)
      .top(box.top)
      .w(box.w)
      .h(box.h)
      .rounded(8)
      .border_1()
      .border_color(t.accent + "99")
      .bg(t.accent + "1f")
      .flex()
      .items_center()
      .justify_center()
      .opacity(view.zone ? 1 : 0)
      .when(view.animate, el => el
        .transition("left", MOTION)
        .transition("top", MOTION)
        .transition("width", MOTION)
        .transition("height", MOTION))
      .transition("opacity", MOTION)
      .child(div()
        .px(10)
        .h(24)
        .flex()
        .items_center()
        .rounded(6)
        .bg(t.popover)
        .border_1()
        .border_color(t.border)
        .text_size(12)
        .text_color(t.foreground)
        .child(s?.word ?? ""))));
}
