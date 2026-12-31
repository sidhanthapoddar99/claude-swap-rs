// The Machines panel, from the footer's Machines row: every machine with its
// state, Add at the foot, and for each machine an on/off switch, an eye that
// hides it from this window, Rename, Delete, and Log in when it needs one. A
// click on a machine's icon opens the icons and colors in the panel's place.
//
// herdr can forget a machine but not pause one, so "off" is cswap's:
// `cswap herdr machine off` writes down what brings it back, then has herdr
// forget it; `on` adds it again under its name (src/herdr_machines.rs).
// Hidden is this window's alone (shared(), keyed by machine name): the
// machine stays connected but leaves the agents list and the Spaces popup.

import { div, svg } from "gpui-kit";
import { v_flex, h_flex, InputState, Input } from "gpui-base";
import { shared, setShared, spaces, machines, run, openOverlay, closeOverlay, props, checking, hc } from "herdr";
import { MACHINES_HIDDEN, PINS, hiddenSet, machineRows, renameRefusal, renamedKeys, renamedAddresses, renamedFolds } from "./decide.js";
import { MACHINE_ICONS, choiceOf, saveChoice, forgetChoice, machineIcon } from "./machine-icons.js";
import { PICKER_H, colorRows, iconRows } from "./icon-picker.js";
import { popupFrame, popupAction, onOffSwitch, POPUP_MAX_H, POPUP_CHROME_H } from "./spaces.js";

// Where the list keeps its folds (cswap-agents/main.js, KeptSet).
const FOLDED = "cswap.folded";
// A row: its name line and its state line.
const ROW_H = 52;
// The note under the title, and room for a rename or a delete to open.
const NOTE_H = 34;
const EDIT_H = 76;
// A machine's icon, after its state dot; the state line starts under the name.
const ICON_W = 22;

// What off means, by the switch and as its tooltip.
const OFF_MEANS = "Off: herdr forgets it, cswap keeps its details, and its terminals keep running there.";

export function machinesMenuHeight() {
  return Math.min(POPUP_MAX_H, POPUP_CHROME_H + Math.max(PICKER_H, NOTE_H + (machines().length + 1) * ROW_H + EDIT_H));
}

// `tools`: the list's own { cswap, complaint }, so cswap is found one way.
export function initMachinesMenu(view, cx, tools) {
  view.menuHandle = cx.focus_handle();
  view.menuHandle.focus();
  view.mData = null;
  view.mError = null;
  view.mBusy = {};
  view.mNote = {};
  view.mEdit = null;
  view.mPick = null;
  view.renameInput = InputState.new({ value: "" });
  view.renameInput.on("submit", (_e, cx) => saveRename(view, cx));
  view.mTools = tools;
  refresh(view, cx);
  // States change by themselves (connecting, needs login): read them again.
  view.mTimer = cx.timer.every(4000, (cx) => refresh(view, cx));
}

function refresh(view, cx) {
  if (checking() || view.mLoading) return;
  view.mLoading = true;
  cx.spawn(async (cx) => {
    try {
      const r = await view.mTools.cswap(["herdr", "machine", "ls", "--json"]);
      if (r.code === 0) {
        view.mData = JSON.parse(r.stdout);
        view.mError = view.mData.error ?? null;
      } else {
        view.mError = view.mTools.complaint(r);
      }
    } catch (e) {
      view.mError = String(e?.message ?? e);
    } finally {
      view.mLoading = false;
      cx.notify();
    }
  });
}

// Leave a rename or a delete: the panel takes the keys again.
function endEdit(view) {
  view.mEdit = null;
  view.menuHandle.focus();
}

// Run one step for a row (`key`): busy while it runs, its error under its
// row. A step's note may name the row it belongs under (`key`, a rename's
// new name).
function act(view, cx, key, busy, step) {
  if (view.mBusy[key]) return;
  view.mBusy[key] = busy;
  delete view.mNote[key];
  endEdit(view);
  cx.notify();
  cx.spawn(async (cx) => {
    try {
      const note = await step();
      if (note) view.mNote[note.key ?? key] = note;
    } catch (e) {
      view.mNote[key] = { text: String(e?.message ?? e), ok: false };
    } finally {
      delete view.mBusy[key];
      cx.notify();
      refresh(view, cx);
    }
  });
}

const failed = (r, fallback) => { throw new Error((r.stderr || r.stdout || fallback).replace(/^cswap:\s*/, "").trim()); };

function switchMachine(view, cx, row) {
  const verb = row.off ? "on" : "off";
  act(view, cx, row.key, row.off ? "Turning on…" : "Turning off…", async () => {
    const r = await view.mTools.cswap(["herdr", "machine", verb, "--json", "--", row.name], 120000);
    if (r.code !== 0) failed(r, `cswap herdr machine ${verb} failed`);
    if (verb === "on" && JSON.parse(r.stdout)?.on?.state === "needs_login") return { text: `${row.name} is back and needs a login.`, ok: true };
    return null;
  });
}

function toggleHidden(row) {
  const store = { ...(shared(MACHINES_HIDDEN) ?? {}) };
  if (store[row.name]) delete store[row.name];
  else store[row.name] = true;
  setShared(MACHINES_HIDDEN, store);
}

function saveRename(view, cx) {
  const edit = view.mEdit;
  const to = view.renameInput.value().trim();
  if (edit?.action !== "rename") return;
  const from = edit.name;
  const why = renameRefusal(to, from, view.mData ?? {});
  if (why === "same name") { endEdit(view); cx.notify(); return; }
  // A name taken here, or by an off machine, would mix the two up.
  if (why) { view.mNote[edit.key] = { text: `Not renamed: ${why}.`, ok: false }; cx.notify(); return; }
  act(view, cx, edit.key, "Renaming…", async () => {
    const icon = choiceOf(shared(MACHINE_ICONS), from);
    const r = await hc(["machine", "rename", "--json", "--", from, to]);
    if (r.code !== 0) failed(r, "hc machine rename failed");
    // What this window keeps for it moves to the new name.
    const hidden = renamedKeys(shared(MACHINES_HIDDEN), from, to);
    if (hidden) setShared(MACHINES_HIDDEN, hidden);
    // The icon it got by its old name stays too.
    saveChoice(to, icon);
    forgetChoice(from);
    const pins = renamedAddresses(shared(PINS), from, to);
    if (pins) setShared(PINS, pins);
    const folds = renamedFolds(shared(FOLDED), from, to);
    if (folds) setShared(FOLDED, folds);
    return { key: to, text: `Renamed ${from} to ${to}.`, ok: true };
  });
}

function remove(view, cx, row) {
  act(view, cx, row.key, "Deleting…", async () => {
    const r = row.off
      ? await view.mTools.cswap(["herdr", "machine", "forget", "--json", "--", row.name])
      : await hc(["machine", "rm", "--json", "--", row.name]);
    if (r.code !== 0) failed(r, "Delete failed");
    const hidden = { ...(shared(MACHINES_HIDDEN) ?? {}) };
    if (hidden[row.name]) { delete hidden[row.name]; setShared(MACHINES_HIDDEN, hidden); }
    forgetChoice(row.name);
    return null;
  });
}

// `hc machine login` asks for a password or a code, so it runs in a
// terminal on this computer, in a tab of one of its spaces.
function logIn(row) {
  const argv = ["hc", "machine", "login", "--", row.name];
  const here = spaces().find((s) => !s.machine);
  closeOverlay(props().overlay);
  if (here) run("tab.new", { space: here.id, name: `Log in to ${row.name}`, argv });
  else run("space.new", { machine: "", name: `Log in to ${row.name}`, argv });
}

function deleteWarning(row) {
  return row.off
    ? `Delete ${row.name}? cswap drops what brings it back (${row.detail}); you would add it again by hand. Its terminals keep running there.`
    : `Delete ${row.name}? Herdr here forgets how to reach it (${row.detail}) and its spaces leave this window; ${row.name}/… addresses stop working. Its terminals keep running there.`;
}

// Pick an icon for one machine, then its color, one click each. The color ends
// it and the list is back, with the new icon; so does "No icon". Nothing is
// kept before that. Escape goes one step back.
function pickerMenu(view, t) {
  const { name, icon } = view.mPick;
  const now = choiceOf(shared(MACHINE_ICONS), name);
  const go = (pick, cx) => { view.mPick = pick; cx.notify(); };
  const done = (choice, cx) => { saveChoice(name, choice); go(null, cx); };
  return popupFrame(t, {
    id: "machines-menu", handle: view.menuHandle, title: `${icon ? "Color" : "Icon"} for ${name}`,
    body: icon
      ? colorRows(t, icon, now?.color ?? null, (color, cx) => done({ icon, color }, cx))
      : iconRows(t, now?.icon ?? null, (picked, cx) => go({ name, icon: picked }, cx)),
    foot: !icon && now ? popupAction(t, "machine-icon-none", "mods/cswap-agents/eye-off.svg", "No icon", (_e, cx) => done(null, cx)) : null,
    onKey: (e, cx) => {
      if (e.key !== "escape") return false;
      go(icon ? { name, icon: null } : null, cx);
      return true;
    },
  });
}

export function machinesMenu(view, t) {
  if (view.mPick) return pickerMenu(view, t);
  const close = () => closeOverlay(props().overlay);
  const rows = machineRows(view.mData ?? {}, hiddenSet(shared(MACHINES_HIDDEN)));
  const icon = (id, path, tip, onClick) => div().id(id).size(24).flex_none().flex().items_center().justify_center().rounded(6)
    .text_color(t.dim).cursor_pointer().hover((s) => s.bg(t.hover).text_color(t.foreground)).tooltip(tip)
    .on_click((_e, cx) => { cx.stop_propagation(); onClick(cx); })
    .child(svg(path).size(14));
  const button = (id, label, onClick, strong = false) => div().id(id).h(26).px(10).flex_none().flex().items_center().rounded(6)
    .text_size(12).cursor_pointer().border_1().border_color(strong ? t.blocked : t.input)
    .text_color(strong ? t.blocked : t.foreground).hover((s) => s.bg(t.hover))
    .on_click((_e, cx) => { cx.stop_propagation(); onClick(cx); }).child(label);
  const dot = (row) => (row.off ? t.dim : row.state === "connected" ? t.ansi2 : row.state === "connecting" ? t.working : t.blocked);

  const machineRow = (row) => {
    const busy = view.mBusy[row.key];
    const note = view.mNote[row.key];
    const edit = view.mEdit?.key === row.key ? view.mEdit : null;
    const id = (what) => `machines-${what}-${row.key}`;
    const line = busy ?? note?.text
      ?? [row.state, row.hidden ? "hidden here" : null, row.temporary ? "temporary" : null, row.detail || null].filter(Boolean).join(" · ");
    return v_flex().id(`machines-${row.key}`).px(8).py(6).gap(2).flex_none().rounded(7).hover((el) => el.bg(t.hover))
      .child(h_flex().h(24).gap(6).items_center()
        .child(div().size(7).flex_none().rounded_full().bg(dot(row)))
        .child(div().id(id("icon")).size(ICON_W).flex_none().flex().items_center().justify_center().rounded(6)
          .cursor_pointer().hover((s) => s.bg(t.hover)).tooltip("Pick an icon and a color")
          .on_click((_e, cx) => {
            cx.stop_propagation();
            endEdit(view);
            view.mPick = { name: row.name, icon: null };
            cx.notify();
          })
          .child(machineIcon(t, row.name, 15) ?? svg("mods/workspace-chrome/server.svg").size(14).text_color(t.dim)))
        .child(div().flex_1().min_w(0).truncate().text_color(row.off ? t.muted : t.foreground).child(row.name))
        .when(row.needsLogin && !busy, (el) => el.child(button(id("login"), "Log in", () => logIn(row))))
        .when(!busy, (el) => el
          .child(icon(id("eye"), `mods/cswap-agents/${row.hidden ? "eye-off" : "eye"}.svg`,
            row.hidden ? "Hidden here: show it in this window" : "Hide it from this window; it stays connected", (cx) => { toggleHidden(row); cx.notify(); }))
          .when(!row.off, (el) => el.child(icon(id("rename"), "mods/workspace-chrome/square-pen.svg", "Rename", (cx) => {
            view.mEdit = { key: row.key, name: row.name, action: "rename" };
            view.renameInput.set_value(row.name);
            view.renameInput.set_selected_range({ start: 0, end: row.name.length });
            view.renameInput.focus();
            cx.notify();
          })))
          .child(icon(id("delete"), "mods/workspace-chrome/x.svg", "Delete", (cx) => { view.mEdit = { key: row.key, name: row.name, action: "delete" }; cx.notify(); })))
        .child(h_flex().flex_none().tooltip(row.canSwitch ? OFF_MEANS : `Can't switch: ${row.why}`)
          .child(onOffSwitch(t, id("switch"), !row.off, (_e, cx) => switchMachine(view, cx, row), !busy && row.canSwitch))))
      .child(div().pl(19 + ICON_W).text_size(11.5).truncate().text_color(note && !note.ok ? t.blocked : t.dim).child(line))
      .when(!row.canSwitch && Boolean(row.why) && !busy && !note, (el) => el.child(div().pl(19 + ICON_W).text_size(11.5).truncate().text_color(t.dim).child(`Can't switch: ${row.why}`)))
      .when(edit?.action === "rename", (el) => el.child(h_flex().pl(13).pt(4).gap(6).items_center()
        .child(Input.new(view.renameInput).flex_1().min_w(0).h(28).px(8).rounded(7).border_1().border_color(t.accent).bg(t.background).text_size(12.5).text_color(t.foreground))
        .child(button(id("rename-cancel"), "Cancel", (cx) => { endEdit(view); cx.notify(); }))
        .child(button(id("rename-save"), "Save", (cx) => saveRename(view, cx)))))
      .when(edit?.action === "delete", (el) => el.child(v_flex().pl(13).pt(4).gap(6)
        .child(div().text_size(12).text_color(t.muted).child(deleteWarning(row)))
        .child(h_flex().gap(6).justify_end()
          .child(button(id("delete-cancel"), "Cancel", (cx) => { endEdit(view); cx.notify(); }))
          .child(button(id("delete-yes"), "Delete", (cx) => remove(view, cx, row), true)))));
  };

  const body = [
    div().px(8).pb(6).text_size(11.5).text_color(t.dim).child(OFF_MEANS),
    ...(view.mData === null && !view.mError ? [div().px(8).py(6).text_color(t.dim).child("Reading machines…")] : []),
    ...(view.mData !== null && rows.length === 0 ? [div().px(8).py(6).text_color(t.dim).child("No other machines yet.")] : []),
    ...rows.map(machineRow),
    ...(view.mError ? [div().px(8).py(6).text_size(12).text_color(t.blocked).child(view.mError)] : []),
  ];
  return popupFrame(t, {
    id: "machines-menu", handle: view.menuHandle, title: "Machines", hint: "eye: hide here", body,
    foot: popupAction(t, "machines-menu-add", "mods/workspace-chrome/plus.svg", "Add machine", () => { close(); openOverlay({ mod: "cswap-machine-add", kind: "dialog", width: 0.6, height: 0.8 }); }),
    onKey: (e) => {
      if (e.key !== "escape") return false;
      if (view.mEdit) endEdit(view);
      else close();
      return true;
    },
  });
}
