// The drop overlay: a clear window over the whole herdr window while an agent
// row is dragged from the agents list. It shows where the agent will go (the
// half of a pane for an edge, the whole pane for a replace) and places it on
// release. The agents list opens it with props { drop: <terminal> }.
//
// It never stays: it closes on release, on a move with the button up (a
// release outside the window), and on a press.

import { div } from "gpui-kit";
import { props, closeOverlay, settings } from "herdr";
import { zoneAt, place } from "./views.js";

const zoom = () => Number(settings()?.zoom) || 1;
const INSET = 4;
const MOTION = { duration: 110, easing: "ease-out" };

export function initDrop(view) {
  view.zone = null;
  view.shown = null; // the last zone shown, kept while the preview fades out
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
  const height = e.bounds?.height ?? 0;
  const zone = zoneAt(e.position, height, props().drop);
  if (same(zone, view.zone)) return;
  view.zone = zone;
  if (zone) view.shown = zone;
  cx.notify();
}

function released(view, e, cx) {
  if (view.closed) return;
  // Where the release is, not where the last move was: outside cancels.
  const zone = zoneAt(e.position, view.height ?? 0, props().drop);
  const terminal = props().drop;
  // The first commands go out before the overlay closes; the pane headers
  // carry the placement on from there.
  if (zone) place(terminal, zone.pane, zone.side, cx);
  close(view);
}

export function renderDrop(view, t) {
  const z = zoom();
  const s = view.shown;
  const r = s?.rect;
  const box = r
    ? { left: (r.x - view.origin.x) / z + INSET, top: (r.y - view.origin.y) / z + INSET, w: Math.max(0, r.w / z - 2 * INSET), h: Math.max(0, r.h / z - 2 * INSET) }
    : { left: 0, top: 0, w: 0, h: 0 };
  return div()
    .id("cswap-drop")
    .size_full()
    .relative()
    .cursor_grabbing()
    .on_size_change((size) => { view.height = size.height; })
    .on_window_mouse_move((e, cx) => moved(view, e, cx))
    .on_window_mouse_up("left", (e, cx) => released(view, e, cx))
    .on_mouse_down("left", (_e, cx) => { cx.stop_propagation(); close(view); })
    .child(div()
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
      .transition("left", MOTION)
      .transition("top", MOTION)
      .transition("width", MOTION)
      .transition("height", MOTION)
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
        .child(s?.word ?? "")));
}
