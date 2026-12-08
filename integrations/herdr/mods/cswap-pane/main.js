// cswap's pane header, a clone of herdr's `pane`. On an agent's pane (awake
// or asleep) its buttons choose how the agent opens: side peek, center peek
// or full page, and ✕ hides the pane while the agent keeps running (it stays
// in the agents list and comes back with a click there). Any other pane gets
// full page (zoom, when split) and ✕ closes it (unless it has live sub-agents,
// in which case ✕ hides it instead of closing them).
//
// The same mod draws two more things, by props:
//   { drop: <terminal> }     the drop overlay while an agent row is dragged
//                            from the agents list (drop.js);
//   { peekBar: <terminal> }  the bar on top of a side peek (bar.js).
// They share views.js, where the pane boxes and side-peek state live.

import { View, div, svg, image } from "gpui-kit";
import { h_flex } from "gpui-base";
import { panes, terminals, props, run, theme, home, layout, notify } from "herdr";
import { paneFrame, viewport, noteRect, forgetRect, takeSideOpen, modeOf, setMode, requestPark, onlyPane, openSide, forgetSide, ASLEEP } from "./views.js";
import { initDrop, renderDrop } from "./drop.js";
import { renderBar } from "./bar.js";

function icon(p, size, color) {
  if (!p?.icon) return null;
  return p.tint ? svg(p.icon).size(size).flex_none().text_color(color) : image(p.icon).w(size).h(size).flex_none();
}

function folder(cwd) {
  if (!cwd) return "";
  const h = home();
  return cwd === h ? "~" : cwd.startsWith(h + "/") ? "~" + cwd.slice(h.length) : cwd;
}

export default class Pane extends View {
  init() {
    this.hovered = false;
    if (props()?.drop) initDrop(this);
  }

  async close() {
    const p = props();
    if (p?.pane) forgetRect(p.pane);
    if (p?.peekBar) forgetSide(p.peekBar, p.overlay);
  }

  button(t, id, file, tip, active, action) {
    return div()
      .id(id)
      .p(3)
      .rounded(4)
      .text_color(active ? t.foreground : t.dim)
      .when(active, el => el.bg(t.selected))
      .tooltip(tip)
      .hover((s) => s.bg(t.hover).text_color(t.foreground))
      .on_click((_e, cx) => {
        cx.stop_propagation();
        action(cx);
      })
      .child(svg(file).size(14));
  }

  // Side or center peek from a pane: it becomes how the agent opens, and the
  // agent leaves the pane for the peek. The last pane of a space stays, since
  // taking it away would close the space; its choice still holds next time.
  peekFrom(p, mode) {
    setMode(p.terminal, mode);
    if (onlyPane(p)) {
      notify({ title: `${p.terminal} stays in its pane`, body: `It is the only pane in this space. From now on it opens as a ${mode} peek.`, level: "info", timeout: 5000 });
      return;
    }
    requestPark(p.terminal);
    if (mode === "side") openSide(p.terminal);
    else run("terminal.peek", { terminal: p.terminal });
  }

  // Full page: the agent takes the whole terminal area. Split, that is a
  // zoom (again: back to the split); alone in its tab, it has it already.
  fullFrom(p, split, agent) {
    if (agent && p.terminal) setMode(p.terminal, "full");
    if (split || p.zoomed) run("pane.zoom", { pane: p.pane });
  }

  // Hide an agent or a terminal with live sub-agents: its pane goes and it
  // keeps running. Never parks the last pane of a space.
  hideButton(t, p) {
    return this.button(t, `ph-x-${p.pane}`, "mods/pane/close.svg", "Hide: it keeps running, greyed in the agents list", false, () => {
      if (onlyPane(p)) {
        notify({ title: `${p.terminal} stays in its pane`, body: "It is the only pane in this space; hiding it would close the space.", level: "info", timeout: 5000 });
        return;
      }
      requestPark(p.terminal);
    });
  }

  render(cx) {
    const t = theme();
    viewport();
    if (props()?.drop) return renderDrop(this, t);
    if (props()?.peekBar) return renderBar(t);
    takeSideOpen(cx);
    // Read panes() and terminals() once per render.
    const ps = panes();
    const p = ps.find((x) => x.pane === props()?.pane);
    if (!p) return div();
    const all = terminals();
    const k = p.terminal ? all.find((x) => x.address === p.terminal) : null;
    const asleep = Boolean(k?.labels?.[ASLEEP]);
    const hasKids = Boolean(p.terminal && all.some((x) => x.state === "live" && x.parent === p.terminal));
    const name = p.name || ((p.program?.agent || p.program?.shell) && p.program.name) || p.title || p.program?.name || "shell";
    const pic = icon(p.program, 14, t.dim);
    const st = p.status;
    const pane = p.pane;
    const agent = Boolean(p.terminal && (p.program?.agent || asleep));
    const keepAlive = agent || hasKids;
    const split = ps.filter(x => x.tab === p.tab).length > 1;
    const mode = agent ? modeOf(p.terminal, all) : null;
    const bottom = paneFrame(layout())?.header?.position === "bottom";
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
      // herdr gives no pane geometry; the header spans its pane, so its box
      // is where the pane is. The drop overlay and the side peek read it.
      .on_window_mouse_move((e) => noteRect(pane, e))
      .on_hover((hovered, cx) => { this.hovered = hovered; cx.notify(); })
      .on_click(() => run("pane.focus", { pane }))
      .when(Boolean(pic), (el) => el.child(pic))
      // The focused pane shows in its header, not in a bright frame.
      .child(div().flex_none().truncate().max_w(260).font_medium().text_color(p.focused ? t.foreground : t.muted).child(name))
      .child(div().flex_1().truncate().text_color(t.dim).child(folder(p.cwd)))
      .when(st === "working", el => el.child(svg("mods/workspace-chrome/spinner.svg").size(12).flex_none().text_color(t.working).spin(900)))
      .when(st === "blocked", el => el.child(div().flex_none().px(6).h(18).flex().items_center().rounded(5).bg(t.blocked + "26").text_size(10.5).font_semibold().text_color(t.blocked).child("Needs you")))
      .when(st === "done", el => el.child(div().size(7).flex_none().rounded(4).bg(t.done)))
      .when(asleep && !st, el => el.child(div().flex_none().text_size(10.5).child("\u{1F4A4}")))
      .when(this.hovered && agent, el => el
        .child(this.button(t, `ph-side-${pane}`, "mods/cswap-pane/side-peek.svg", "Side peek: open it in a panel at the right", mode === "side", () => this.peekFrom(p, "side")))
        .child(this.button(t, `ph-center-${pane}`, "mods/cswap-pane/center-peek.svg", "Center peek: open it over the panes", mode === "center", () => this.peekFrom(p, "center"))))
      .when(this.hovered && (agent || split || p.zoomed), el => el
        .child(this.button(t, `ph-full-${pane}`, p.zoomed ? "mods/pane/unzoom.svg" : "mods/cswap-pane/full-page.svg",
          p.zoomed ? "Back to the split" : split ? "Full page: fill the terminal area" : "Full page: how it opens",
          mode === "full" && !split, () => this.fullFrom(p, split, agent))))
      .when(this.hovered, el => el
        .child(keepAlive
          ? this.hideButton(t, p)
          : this.button(t, `ph-x-${pane}`, "mods/pane/close.svg", "Close", false, () => run("pane.close", { pane }))));
  }
}
