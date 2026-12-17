// Spaces, for the agents list and the footer's Spaces popup: each space's
// mark, the machines in list order, and the popup itself. The popup is drawn
// by this mod (`props.spacesMenu`), so the marks and the jump to a space live
// in one place. A click in the popup leaves a job in `shared("cswap.goto")`;
// the agents list, which stays when the popup closes, takes it.

import { div, image, svg } from "gpui-kit";
import { v_flex, h_flex } from "gpui-base";
import { spaces, agents, panes, terminals, machines, shared, setShared, layoutOptions, run, openOverlay, closeOverlay, props } from "herdr";
import { machineOf, sleepState, MACHINES_HIDDEN, hiddenSet, shownSpaces, statusColor, spaceByWhere, nextId, ROW_H, GROUP_GAP, HEAD_GAP } from "./decide.js";

export const GOTO = "cswap.goto";

// The colors herdr's Spaces list gives spaces, kept by space id in
// shared("space.colors"), and how each looks on a mark (as herdr draws them).
const PALETTE = ["ansi6", "ansi3", "ansi4", "ansi5", "ansi2", "ansi1"];
const MARK = { ansi6: "#22a99a", ansi3: "#e3814f", ansi4: "#5b8def", ansi5: "#8b7cf6", ansi2: "#3fae6a", ansi1: "#d9649a" };

// A space's leading emoji, else its first letter (herdr's rule).
const EMOJI = /^(?:[#*0-9]\uFE0F?\u20E3|\p{Regional_Indicator}{2}|(?:\p{Emoji_Presentation}|(?=[\u{1F000}-\u{1FFFF}])\p{Extended_Pictographic}|\p{Extended_Pictographic}(?=\uFE0F)|\p{Emoji_Modifier_Base}(?=\p{Emoji_Modifier}))\uFE0F?[\p{Emoji_Modifier}\u{E0020}-\u{E007F}]*(?:\u200D\p{Extended_Pictographic}\uFE0F?\p{Emoji_Modifier}?)*)(?![\p{Grapheme_Extend}\p{Emoji_Modifier}\u200D])/u;
const initial = (name) => EMOJI.exec(name)?.[0] ?? ([...name][0]?.toUpperCase() ?? "?");

function fill(t, id) {
  const color = (shared("space.colors") ?? {})[id] ?? PALETTE[0];
  return color.startsWith("#") ? color : (MARK[color] ?? t[color] ?? MARK.ansi6);
}

// The mark before a space's name: a colored square with its letter, or a
// colored dot (Settings › Look › Space marks).
export function spaceMark(t, s, size = 16) {
  if (layoutOptions().space_marks === "color") {
    return h_flex().size(size).flex_none().items_center().justify_center().child(div().size(8).rounded_full().bg(fill(t, s.id)));
  }
  return h_flex().size(size).flex_none().rounded(4).bg(fill(t, s.id)).items_center().justify_center()
    .text_size(Math.round(size * 0.6)).font_bold().text_color("#ffffff").child(initial(s.name));
}

// The agent's icon from the app's program table: a one-color glyph or a picture.
export function icon(p, size, color) {
  if (!p?.icon) return null;
  return p.tint ? svg(p.icon).size(size).flex_none().text_color(color) : image(p.icon).w(size).h(size).flex_none();
}

// A group's header, in the agents list and in the Restore dialog: its label
// and, when given, its count. The caller adds the click that folds it, and
// what stands at its right end. As tall as an agent row, so folded headers
// stack as a list; an open one keeps HEAD_GAP to its first row (each row
// brings GROUP_GAP).
export function groupHead(t, { id, label, open, count = null, color = t.dim }) {
  return h_flex()
    .id(id)
    .relative()
    .px(8)
    .h(ROW_H)
    .when(open, (el) => el.mb(HEAD_GAP - GROUP_GAP))
    .flex_none()
    .gap(6)
    .items_center()
    .text_size(11)
    .font_medium()
    .child(div().truncate().text_color(color).child(label))
    .when(count !== null, (el) => el.child(div().text_color(t.dim).child(String(count))))
    .child(div().flex_1());
}

// Which way a header's group is folded.
export const foldMark = (t, open) => svg(`mods/workspace-chrome/chevron-${open ? "down" : "right"}.svg`).size(11).flex_none().text_color(t.dim);

// Compute updated space colors without writing shared state inside render;
// caller writes `setShared("space.colors", kept)` outside render when non-null.
export function nextColors(sp) {
  const stored = shared("space.colors") ?? {};
  const ids = new Set(sp.map((s) => s.id));
  const kept = Object.fromEntries(Object.entries(stored).filter(([id]) => ids.has(id)));
  let changed = Object.keys(kept).length !== Object.keys(stored).length;
  for (const s of sp) {
    if (kept[s.id] || s.name === "~") continue;
    const uses = (c) => Object.values(kept).filter((v) => v === c).length;
    kept[s.id] = PALETTE.reduce((best, c) => (uses(c) < uses(best) ? c : best));
    changed = true;
  }
  return changed ? kept : null;
}

// The machines this computer hides (the Machines panel's eye).
export const hiddenMachines = () => hiddenSet(shared(MACHINES_HIDDEN));

// Every machine with spaces or a layout here: this computer first, then by
// name. `offline`: its layout cannot be read now. A hidden machine is left
// out, unless it holds the shown space.
export function machineList(sp = spaces(), hidden = hiddenMachines()) {
  const layoutOf = new Map(machines().map((m) => [m.name ?? null, m.layout]));
  const names = new Set([null, ...layoutOf.keys(), ...sp.map((s) => s.machine ?? null)]);
  return [...names]
    .filter((n) => n === null || !hidden.has(n) || sp.some((s) => s.active && (s.machine ?? null) === n))
    .sort((a, b) => (a === null ? -1 : b === null ? 1 : a.localeCompare(b)))
    .map((name) => ({ name, offline: name !== null && layoutOf.get(name) === "unavailable" }));
}

// A machine's heading: small, uppercase. `divider`: a line above it, after
// `gap` px, when other content comes before it. `fold`: the agents list's
// fold ({ open, count, mark, toggle(cx) }): a click on the heading folds the
// machine's section, a chevron says which way, and folded it shows the count
// and `mark` (the most urgent state). The + always starts a new space there.
export function machineHead(t, m, { divider = false, gap = 6, height = 26, id = "machine", onNew = null, fold = null } = {}) {
  const key = m.name ?? "local";
  return v_flex().id(`${id}-${key}`).flex_none()
    .when(divider, (el) => el.mt(gap).border_t(1).border_color(t.border))
    .child(h_flex().id(`${id}-row-${key}`).h(height).px(8).gap(7).items_center().text_size(10.5).font_medium()
      .text_color(m.offline ? t.dim : t.muted)
      .when(m.offline, (el) => el.opacity(0.6))
      .when(Boolean(fold), (el) => el.cursor_pointer()
        .hover((s) => s.text_color(t.foreground))
        .on_click((_e, cx) => fold.toggle(cx)))
      .child(svg(`mods/workspace-chrome/${m.name ? "server" : "monitor"}.svg`).size(12).flex_none())
      .child(div().flex_none().max_w(160).truncate().child((m.name ?? "This computer").toUpperCase()))
      .when(Boolean(fold) && !fold.open, (el) => el.child(div().flex_none().text_color(t.dim).child(String(fold.count))))
      .child(div().flex_1())
      .when(m.offline, (el) => el.child(div().flex_none().child("offline")))
      .when(!m.offline, (el) => el.child(div().id(`${id}-new-${key}`).flex_none().px(4).rounded(4)
        .text_size(13).text_color(t.dim).cursor_pointer()
        .hover((s) => s.bg(t.hover).text_color(t.foreground))
        .tooltip(`New space on ${m.name ?? "this computer"}`)
        .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
        .on_click((_e, cx) => {
          cx.stop_propagation();
          if (onNew) onNew();
          else run("space.new", { machine: m.name ?? "" });
        })
        .child("+")))
      .when(Boolean(fold?.mark), (el) => el.child(fold.mark))
      .when(Boolean(fold), (el) => el.child(foldMark(t, fold.open))));
}

// herdr's own space menu: rename, worktrees, close.
export function openSpaceMenu(id) {
  openOverlay({ mod: "menu", kind: "popup", width: 200, height: 260, props: { tab: "space", target: { id } } });
}

// Ask the agents list to show a space: unfold it, scroll to it, select its first agent.
export function goTo(id) {
  setShared(GOTO, { id: nextId(shared(GOTO)), space: id });
}

// ------------------------------------------------------------- the popup
// Opened from the footer's Spaces row. `view` is the popup's View: it holds
// the keyboard handle, the highlighted row and a drag in progress.

export function initSpacesMenu(view, cx) {
  view.menuIndex = -1;
  view.pressed = null;
  view.over = null;
  view.menuHandle = cx.focus_handle();
  view.menuHandle.focus();
}

const STATUS_RANK = { error: 3, blocked: 3, done: 2, working: 1 };

// Each shown space's agents and sleepers, and the spaces where an agent
// reports an error (herdr's space state folds it into "blocked"). A hidden
// machine's terminals count nowhere, and a terminal only ever counts in a
// space on its own machine.
function spaceCounts(sp, hidden = hiddenMachines()) {
  const count = new Map();
  const errors = new Set();
  const counted = new Set();
  const away = (address) => hidden.has(machineOf(address));
  for (const a of agents()) {
    if (away(a.address)) continue;
    count.set(a.space, (count.get(a.space) ?? 0) + 1);
    counted.add(a.address);
  }
  const tabToSpace = new Map(sp.flatMap((s) => s.tabs.map((tb) => [tb.id, s.id])));
  const paneSpace = new Map();
  for (const p of panes()) {
    const sid = tabToSpace.get(p.tab);
    if (p.terminal && sid) paneSpace.set(p.terminal, sid);
  }
  const listed = new Map(agents().map((a) => [a.address, a.status]));
  for (const k of terminals()) {
    if (k.state !== "live" || away(k.address)) continue;
    const sid = paneSpace.get(k.address) ?? spaceByWhere(sp, k)?.id;
    if (!sid) continue;
    if (k.status === "error") errors.add(sid);
    if (counted.has(k.address) || !sleepState(k, { listed }).asleep) continue;
    count.set(sid, (count.get(sid) ?? 0) + 1);
  }
  return { count, errors };
}

export function spacesMenu(view, t) {
  const sp = shownSpaces(spaces(), hiddenMachines());
  const ms = machineList(sp);
  const many = ms.length > 1;
  const { count, errors } = spaceCounts(sp);
  const order = ms.flatMap((m) => sp.filter((s) => (s.machine ?? null) === m.name));
  const close = () => closeOverlay(props().overlay);
  const pick = (s) => { close(); goTo(s.id); };
  const cancelDrag = (cx) => {
    if (view.pressed === null) return;
    view.pressed = null;
    view.over = null;
    cx.notify();
  };

  const row = (s, index) => {
    const from = view.pressed === null ? -1 : sp.findIndex((x) => x.id === view.pressed);
    const at = sp.findIndex((x) => x.id === s.id);
    const n = count.get(s.id) ?? 0;
    const loud = errors.has(s.id) ? "error" : STATUS_RANK[s.status] ? s.status : null;
    return h_flex().id(`spaces-${s.id}`).relative().h(30).px(8).gap(9).flex_none().items_center().rounded(7)
      .cursor_pointer()
      .when(s.active, (el) => el.bg(t.selected))
      .when(view.menuIndex === index, (el) => el.bg(t.hover))
      .hover((el) => el.bg(t.hover))
      .when(view.pressed === s.id && view.over !== s.id, (el) => el.opacity(0.5))
      // Where a dragged space will land.
      .when(view.pressed !== null && view.over === s.id && view.pressed !== s.id, (el) => el.child(
        div().absolute().left(0).right(0).h(2).bg(t.accent)
          .when(from < at, (line) => line.bottom(0))
          .when(from > at, (line) => line.top(0))))
      .on_mouse_down("left", (_e, cx) => { cx.stop_propagation(); view.pressed = s.id; view.over = s.id; cx.notify(); })
      .on_mouse_move((_e, cx) => {
        if (view.pressed === null) return;
        const source = sp.find((x) => x.id === view.pressed);
        // A space moves only among its machine's spaces.
        const over = source && (source.machine ?? null) === (s.machine ?? null) ? s.id : null;
        if (view.over !== over) { view.over = over; cx.notify(); }
      })
      .on_mouse_up("left", (_e, cx) => {
        cx.stop_propagation();
        const from = view.pressed;
        view.pressed = null;
        view.over = null;
        const live = spaces();
        const source = live.find((x) => x.id === from);
        const targetAt = live.findIndex((x) => x.id === s.id);
        if (from !== null && from !== s.id && source && (source.machine ?? null) === (s.machine ?? null) && targetAt !== -1) {
          run("space.move", { id: from, index: targetAt + 1 });
        } else if (from === s.id) {
          pick(s);
        }
        cx.notify();
      })
      .on_mouse_down("right", (_e, cx) => { cx.stop_propagation(); close(); openSpaceMenu(s.id); })
      .child(spaceMark(t, s, 16))
      .child(div().flex_1().min_w(0).truncate().text_color(s.active ? t.foreground : t.muted).child(s.name))
      // Fixed columns: the count, then the state dot, so nothing moves when either changes.
      .child(div().w(22).flex_none().text_right().text_size(11).text_color(t.dim).child(n ? String(n) : ""))
      .child(h_flex().w(10).flex_none().items_center().justify_center()
        .when(Boolean(loud), (el) => el.child(div().size(6).rounded_full().bg(statusColor(t, loud)))));
  };

  let index = 0;
  const body = ms.flatMap((m, i) => {
    const mine = sp.filter((s) => (s.machine ?? null) === m.name);
    const rows = mine.map((s) => row(s, index++));
    if (!many) return rows;
    return [machineHead(t, m, { divider: i > 0, id: "spaces-machine", onNew: () => { close(); run("space.new", { machine: m.name ?? "" }); } }), ...rows];
  });

  return popupFrame(t, {
    id: "spaces-menu", handle: view.menuHandle, title: "Spaces", hint: "drag to reorder", body,
    foot: popupAction(t, "spaces-menu-new", "mods/workspace-chrome/plus.svg", "New space", () => { close(); run("space.new"); }),
    onKey: (e) => {
      if (e.key === "down") view.menuIndex = (view.menuIndex + 1) % Math.max(order.length, 1);
      else if (e.key === "up") view.menuIndex = view.menuIndex <= 0 ? order.length - 1 : view.menuIndex - 1;
      else if (e.key === "enter" || e.key === "space") { const s = order[view.menuIndex]; if (s) pick(s); }
      else if (e.key === "escape") close();
      else return false;
      return true;
    },
  })
    .on_window_mouse_move((e, cx) => { if (view.pressed !== null && e.pressed_button !== "left") cancelDrag(cx); })
    .on_mouse_up("left", (_e, cx) => cancelDrag(cx));
}

// The popup's height for its spaces: herdr sizes a popup to this at most.
export function spacesMenuHeight(sp = shownSpaces(spaces(), hiddenMachines())) {
  const ms = machineList(sp);
  return Math.min(POPUP_MAX_H, POPUP_CHROME_H + sp.length * 30 + (ms.length > 1 ? ms.length * 32 : 0));
}

// ------------------------------------------------- what the popups share
// The Spaces popup and the Machines panel: a title row, a scrolling body, a
// line, and one action at the foot. `onKey(e)` returns true for a key it took.
export const POPUP_MAX_H = 440;
// Padding, title row, line and foot action: what a popup holds besides its body.
export const POPUP_CHROME_H = 8 + 28 + 9 + 30;

export function popupFrame(t, { id, handle, title, hint = "", body, foot, onKey }) {
  return v_flex().id(id).track_focus(handle)
    .w_full().max_h(POPUP_MAX_H).p(4).bg(t.popover).text_size(12.8)
    .on_key_down((e, cx) => {
      if (!onKey(e, cx)) return;
      cx.stop_propagation();
      cx.notify();
    })
    .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
    .child(h_flex().h(28).px(8).gap(8).flex_none().items_center().text_size(11).text_color(t.dim)
      .child(div().flex_1().child(title))
      .child(div().flex_none().child(hint)))
    .child(v_flex().id(`${id}-list`).flex_1().min_h(0).overflow_y_scrollbar().children(body))
    .child(div().mx(4).my(4).h(1).flex_none().bg(t.border))
    .child(foot);
}

// A popup's foot action: an icon and a label, a whole row to click.
export function popupAction(t, id, icon, label, onClick) {
  return h_flex().id(id).h(30).px(8).gap(9).flex_none().items_center().rounded(7)
    .text_color(t.foreground).cursor_pointer().hover((el) => el.bg(t.hover))
    .on_click(onClick)
    .child(svg(icon).size(14).flex_none().text_color(t.muted))
    .child(div().flex_1().child(label));
}

// An on/off switch, drawn as herdr's Settings draws its own (36 × 20, the
// accent when on), which a mod cannot import. Disabled: dimmed, no click.
export function onOffSwitch(t, id, on, onClick, enabled = true) {
  return div().id(id).w(36).h(20).flex_none().rounded(10).p(2).flex()
    .bg(on ? t.accent : t.hover)
    .when(on, (el) => el.justify_end())
    .when(enabled, (el) => el.cursor_pointer().on_click(onClick))
    .when(!enabled, (el) => el.opacity(0.45))
    .child(div().w(16).h(16).rounded(8).bg(on ? t.accent_foreground : t.muted));
}
