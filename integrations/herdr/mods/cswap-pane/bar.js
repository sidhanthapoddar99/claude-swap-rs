// Header bar for a docked side-peek pane (split to the right of its parent
// agent): shows who it is and its status, with controls for center peek, full
// page (its own tab), and close (parks it so the parent pane grows back).

import { div, svg } from "gpui-kit";
import { h_flex } from "gpui-base";
import { run } from "herdr";
import { noteRect, noteSize, setMode, keepAsTab, requestPark } from "./views.js";

function button(t, id, file, tip, action) {
  return div()
    .id(id)
    .p(3)
    .rounded(4)
    .text_color(t.dim)
    .tooltip(tip)
    .hover((s) => s.bg(t.hover).text_color(t.foreground))
    .on_click((_e, cx) => { cx.stop_propagation(); action(cx); })
    .child(svg(file).size(14));
}

export function renderBar(t, { p, name, pic, st, asleep, waking, bottom }) {
  const pane = p.pane;
  const address = p.terminal;
  return h_flex()
    .id(`pane-head-${pane}`)
    .size_full()
    .px(10)
    .gap(8)
    .items_center()
    .bg(t.background)
    .when(bottom, el => el.border_t(1))
    .when(!bottom, el => el.border_b(1))
    .border_color(t.border)
    .text_size(12)
    .on_size_change((size) => noteSize(pane, size))
    .on_window_mouse_move((e) => noteRect(pane, e))
    .on_click(() => run("pane.focus", { pane }))
    .when(Boolean(pic), el => el.child(pic))
    .child(div().flex_none().truncate().max_w(240).font_medium().text_color(p.focused ? t.foreground : t.muted).child(name))
    .child(div().flex_1().truncate().text_color(t.dim).child(address))
    .when(st === "working", el => el.child(svg("mods/workspace-chrome/spinner.svg").size(12).flex_none().text_color(t.working).spin(900)))
    .when(st === "blocked", el => el.child(div().flex_none().px(6).h(18).flex().items_center().rounded(5).bg(t.blocked + "26").text_size(10.5).font_semibold().text_color(t.blocked).child("Needs you")))
    .when(st === "done", el => el.child(div().size(7).flex_none().rounded(4).bg(t.done)))
    .when(waking && !st, el => el.child(svg("mods/workspace-chrome/spinner.svg").size(12).flex_none().text_color(t.dim).spin(900)))
    .when(asleep && !waking && !st, el => el.child(div().flex_none().text_size(10.5).child("\u{1F4A4}")))
    .child(button(t, `peek-center-${pane}`, "mods/cswap-pane/center-peek.svg", "Center peek: open it over the panes", () => {
      setMode(address, "center");
      requestPark(address, "center");
    }))
    .child(button(t, `peek-full-${pane}`, "mods/cswap-pane/full-page.svg", "Full page: give it a tab of its own", () => {
      setMode(address, "full");
      keepAsTab(address);
    }))
    .child(button(t, `peek-close-${pane}`, "mods/pane/close.svg", "Close from view: it keeps running", () => {
      requestPark(address);
    }));
}
