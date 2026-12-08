// The bar on top of a side peek: who it is and how it is doing, then center
// peek, full page and close. Props: { peekBar: <terminal>, overlay }.
// The side peek is a window, so a press on the bar moves it; the buttons stop
// their press so they click instead.

import { div, svg, image } from "gpui-kit";
import { h_flex } from "gpui-base";
import { terminals, agents, shared, props, run, theme } from "herdr";
import { closeSide, setMode, keepAsTab, noteSideBar, ASLEEP } from "./views.js";

function icon(p, size, color) {
  if (!p?.icon) return null;
  return p.tint ? svg(p.icon).size(size).flex_none().text_color(color) : image(p.icon).w(size).h(size).flex_none();
}

// A terminal without a pane is not in agents(): its raw word, an error
// counting as blocked.
function statusOf(address, k) {
  const s = agents().find(a => a.address === address)?.status ?? k?.status ?? null;
  return s === "error" ? "blocked" : s;
}

function button(t, id, file, tip, action) {
  return div()
    .id(id)
    .p(3)
    .rounded(4)
    .text_color(t.dim)
    .tooltip(tip)
    .hover((s) => s.bg(t.hover).text_color(t.foreground))
    .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
    .on_click((_e, cx) => { cx.stop_propagation(); action(cx); })
    .child(svg(file).size(14));
}

function tellingTitle(raw, prog) {
  const live = (raw ?? "").replace(/^[^\p{L}\p{N}]+/u, "").trim();
  if (!live || live === prog?.name) return null;
  if (/^[~/]|^[A-Za-z]:\\/.test(live) || live.includes("@") || live.toLowerCase() === prog?.key) return null;
  return live;
}

export function renderBar(t) {
  const address = props().peekBar;
  const overlay = props().overlay;
  const k = terminals().find(x => x.address === address);
  const name = shared("cswap.names")?.[address] || k?.name || tellingTitle(k?.title, k?.program) || k?.program?.name || address;
  const pic = icon(k?.program, 14, t.dim);
  const st = statusOf(address, k);
  const asleep = Boolean(k?.labels?.[ASLEEP]);
  return h_flex()
    .id("cswap-side-bar")
    .on_window_mouse_move((e) => noteSideBar(e))
    .size_full()
    .px(10)
    .gap(8)
    .items_center()
    .bg(t.background)
    .border_b(1)
    .border_color(t.border)
    .text_size(12)
    .when(Boolean(pic), el => el.child(pic))
    .child(div().flex_none().truncate().max_w(220).font_medium().text_color(t.foreground).child(name))
    .child(div().flex_1().truncate().text_color(t.dim).child(address))
    // Fixed slot for the status, so the buttons never move.
    .child(h_flex().w(14).flex_none().items_center().justify_center()
      .when(st === "working", el => el.child(svg("mods/workspace-chrome/spinner.svg").size(12).text_color(t.working).spin(900)))
      .when(st === "blocked", el => el.child(div().size(7).rounded(4).bg(t.blocked)))
      .when(st === "done", el => el.child(div().size(7).rounded(4).bg(t.done)))
      .when(!st && asleep, el => el.child(div().text_size(10.5).child("\u{1F4A4}"))))
    .child(button(t, "side-center", "mods/cswap-pane/center-peek.svg", "Center peek: open it over the panes", () => {
      closeSide(overlay);
      setMode(address, "center");
      run("terminal.peek", { terminal: address });
    }))
    .child(button(t, "side-full", "mods/cswap-pane/full-page.svg", "Full page: give it a tab of its own", () => {
      closeSide(overlay);
      setMode(address, "full");
      keepAsTab(address);
    }))
    .child(button(t, "side-close", "mods/pane/close.svg", "Close the peek. It keeps running.", () => closeSide(overlay)));
}
