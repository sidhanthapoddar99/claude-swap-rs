// Spaces, for the agents list and the footer's Spaces popup: each space's
// mark, the machines in list order, and the popup itself. The popup is drawn
// by this mod (`props.spacesMenu`), so the marks and the jump to a space live
// in one place. A click in the popup leaves a job in `shared("cswap.goto")`;
// the agents list, which stays when the popup closes, takes it.

import { div, svg } from "gpui-kit";
import { v_flex, h_flex } from "gpui-base";
import { spaces, agents, machines, shared, setShared, layoutOptions, run, openOverlay, closeOverlay, props } from "herdr";

export const GOTO = "cswap.goto";

// The colors herdr's Spaces list gives spaces, kept by space id in
// shared("space.colors"), and how each looks on a mark (as herdr draws them).
const PALETTE = ["ansi6", "ansi3", "ansi4", "ansi5", "ansi2", "ansi1"];
const MARK = { ansi6: "#22a99a", ansi3: "#e3814f", ansi4: "#5b8def", ansi5: "#8b7cf6", ansi2: "#3fae6a", ansi1: "#d9649a" };

// A space's leading emoji, else its first letter (herdr's rule).
const EMOJI = /^(?:[#*0-9]️?⃣|\p{Regional_Indicator}{2}|(?:\p{Emoji_Presentation}|(?=[\u{1F000}-\u{1FFFF}])\p{Extended_Pictographic}|\p{Extended_Pictographic}(?=️)|\p{Emoji_Modifier_Base}(?=\p{Emoji_Modifier}))️?[\p{Emoji_Modifier}\u{E0020}-\u{E007F}]*(?:‍\p{Extended_Pictographic}️?\p{Emoji_Modifier}?)*)(?![\p{Grapheme_Extend}\p{Emoji_Modifier}‍])/u;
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

// herdr's Spaces list gave each new space the color used least. That list is
// gone from this layout, so the agents list does it, the same way.
export function keepColors(sp) {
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
  if (changed) setShared("space.colors", kept);
}

// Every machine with spaces or a layout here: this computer first, then by
// name. `offline`: its layout cannot be read now.
export function machineList(sp = spaces()) {
  const layoutOf = new Map(machines().map((m) => [m.name ?? null, m.layout]));
  const names = new Set([null, ...layoutOf.keys(), ...sp.map((s) => s.machine ?? null)]);
  return [...names]
    .sort((a, b) => (a === null ? -1 : b === null ? 1 : a.localeCompare(b)))
    .map((name) => ({ name, offline: name !== null && layoutOf.get(name) === "unavailable" }));
}

// A machine's heading: small, uppercase, with a line above every one after the first.
export function machineHead(t, m, first, id = "machine") {
  return v_flex().id(`${id}-${m.name ?? "local"}`).flex_none()
    .when(!first, (el) => el.mt(6).border_t(1).border_color(t.border))
    .child(h_flex().h(26).px(8).gap(7).items_center().text_size(10.5).font_medium()
      .text_color(m.offline ? t.dim : t.muted)
      .when(m.offline, (el) => el.opacity(0.6))
      .child(svg(`mods/workspace-chrome/${m.name ? "server" : "monitor"}.svg`).size(12).flex_none())
      .child(div().flex_1().min_w(0).truncate().child((m.name ?? "This computer").toUpperCase()))
      .when(m.offline, (el) => el.child(div().flex_none().child("offline")))
      .when(!m.offline, (el) => el.child(div().id(`${id}-new-${m.name ?? "local"}`).flex_none().px(4).rounded(4)
        .text_size(13).text_color(t.dim).cursor_pointer()
        .hover((s) => s.bg(t.hover).text_color(t.foreground))
        .tooltip(`New space on ${m.name ?? "this computer"}`)
        .on_click((_e, cx) => { cx.stop_propagation(); run("space.new", { machine: m.name ?? "" }); })
        .child("+"))));
}

// herdr's own space menu: rename, worktrees, close.
export function openSpaceMenu(id) {
  openOverlay({ mod: "menu", kind: "popup", width: 200, height: 260, props: { tab: "space", target: { id } } });
}

// Ask the agents list to show a space: unfold it, scroll to it, select its first agent.
export function goTo(id) {
  setShared(GOTO, { id: Date.now(), space: id });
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

const STATUS_RANK = { blocked: 3, done: 2, working: 1 };

export function spacesMenu(view, t) {
  const sp = spaces();
  const ms = machineList(sp);
  const many = ms.length > 1;
  const count = new Map();
  for (const a of agents()) count.set(a.space, (count.get(a.space) ?? 0) + 1);
  const order = ms.flatMap((m) => sp.filter((s) => (s.machine ?? null) === m.name));
  const close = () => closeOverlay(props().overlay);
  const pick = (s) => { close(); goTo(s.id); };

  const row = (s, index) => {
    const from = view.pressed === null ? -1 : sp.findIndex((x) => x.id === view.pressed);
    const at = sp.findIndex((x) => x.id === s.id);
    const n = count.get(s.id) ?? 0;
    const loud = STATUS_RANK[s.status] ? s.status : null;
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
      .on_mouse_down("left", () => { view.pressed = s.id; view.over = s.id; })
      .on_mouse_move((_e, cx) => {
        const source = sp.find((x) => x.id === view.pressed);
        // A space moves only among its machine's spaces.
        const over = source && (source.machine ?? null) === (s.machine ?? null) ? s.id : null;
        if (view.pressed !== null && view.over !== over) { view.over = over; cx.notify(); }
      })
      .on_mouse_up("left", (_e, cx) => {
        const from = view.pressed, over = view.over;
        view.pressed = null;
        view.over = null;
        if (from !== null && over === s.id && from !== s.id) run("space.move", { id: from, index: at + 1 });
        else if (from === s.id) pick(s);
        cx.notify();
      })
      .on_mouse_down("right", (_e, cx) => { cx.stop_propagation(); close(); openSpaceMenu(s.id); })
      .child(spaceMark(t, s, 16))
      .child(div().flex_1().min_w(0).truncate().text_color(s.active ? t.foreground : t.muted).child(s.name))
      // Fixed columns: the count, then the state dot, so nothing moves when either changes.
      .child(div().w(22).flex_none().text_right().text_size(11).text_color(t.dim).child(n ? String(n) : ""))
      .child(h_flex().w(10).flex_none().items_center().justify_center()
        .when(Boolean(loud), (el) => el.child(div().size(6).rounded_full().bg(t[loud] ?? t.dim))));
  };

  let index = 0;
  const body = ms.flatMap((m, i) => {
    const mine = sp.filter((s) => (s.machine ?? null) === m.name);
    const rows = mine.map((s) => row(s, index++));
    if (!many) return rows;
    return [machineHead(t, m, i === 0, "spaces-machine"), ...rows];
  });

  return v_flex().id("spaces-menu").track_focus(view.menuHandle)
    .w_full().max_h(440).p(4).bg(t.popover).text_size(12.8)
    .on_key_down((e, cx) => {
      if (e.key === "down") view.menuIndex = (view.menuIndex + 1) % Math.max(order.length, 1);
      else if (e.key === "up") view.menuIndex = view.menuIndex <= 0 ? order.length - 1 : view.menuIndex - 1;
      else if (e.key === "enter" || e.key === "space") { const s = order[view.menuIndex]; if (s) pick(s); }
      else if (e.key === "escape") close();
      else return;
      cx.stop_propagation();
      cx.notify();
    })
    .on_mouse_up("left", (_e, cx) => { view.pressed = null; view.over = null; cx.notify(); })
    .child(h_flex().h(28).px(8).gap(8).flex_none().items_center().text_size(11).text_color(t.dim)
      .child(div().flex_1().child("Spaces"))
      .child(div().flex_none().child("drag to reorder")))
    .child(v_flex().id("spaces-menu-list").flex_1().min_h(0).overflow_y_scrollbar().children(body))
    .child(div().mx(4).my(4).h(1).flex_none().bg(t.border))
    .child(h_flex().id("spaces-menu-new").h(30).px(8).gap(9).flex_none().items_center().rounded(7)
      .text_color(t.foreground).cursor_pointer().hover((el) => el.bg(t.hover))
      .on_click(() => { close(); run("space.new"); })
      .child(svg("mods/workspace-chrome/plus.svg").size(14).flex_none().text_color(t.muted))
      .child(div().flex_1().child("New space")));
}

// The popup's height for its spaces: herdr sizes a popup to this at most.
export function spacesMenuHeight(sp = spaces()) {
  const ms = machineList(sp);
  return Math.min(440, 8 + 28 + sp.length * 30 + (ms.length > 1 ? ms.length * 32 : 0) + 9 + 30);
}
