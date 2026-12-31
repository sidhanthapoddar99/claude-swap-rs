// The icon and color a person gives another machine, picked in the Machines
// panel and shown after the agent's icon on each row that runs there. Kept on
// this computer by machine name, in shared(). A machine nobody picked one for
// gets one by its name, so it keeps it. icons/LICENSE.txt says where the icons
// are from.

import { div, svg } from "gpui-kit";
import { shared, setShared } from "herdr";

// { "<machine>": { icon, color } }: names from the two lists below, or
// `icon: null` for a machine that is to have none.
export const MACHINE_ICONS = "cswap.machines.icons";

// As the picker shows them, ten in a row: makes, places and kinds of machine
// first, then the rest.
export const ICONS = [
  "apple", "nvidia", "asus", "aws", "azure", "google-cloud", "nas", "home-server", "laptop", "pc-case",
  "linux", "ubuntu", "raspberry-pi", "proxmox", "docker", "intel", "amd", "dell", "lenovo", "synology",
  "monitor", "server", "hard-drive", "database", "cpu", "terminal", "smartphone", "tablet", "umbrella", "music",
  "cloud", "router", "wifi", "globe", "house", "building-2", "factory", "warehouse", "briefcase", "rocket",
  "zap", "flame", "star", "heart", "moon", "sun", "snowflake", "leaf", "tree-pine", "mountain",
  "coffee", "pizza", "gamepad-2", "headphones", "camera", "palette", "hammer", "lightbulb", "key", "shield",
  "bot", "ghost", "skull", "cat", "dog", "bird", "fish", "rabbit", "turtle", "bug",
  "crown", "gem", "anchor", "compass", "flag", "trophy", "puzzle", "atom", "flask-conical", "package",
];
export const PER_ROW = 10;

// Mid tones, which read on a dark and on a light sidebar. The first is the
// theme's own text color.
export const COLORS = {
  default: null, gray: "#8b8f98", brown: "#b07d62", yellow: "#d9a21b", orange: "#e3772e",
  green: "#36a165", blue: "#4a8df0", purple: "#9a6cf0", pink: "#dc5a9c", red: "#e0524d",
};
// What a machine can get by itself: no brand and no kind of machine, which
// would say something of it that may be wrong, and no color that looks unset.
const BY_ITSELF = ICONS.slice(ICONS.indexOf("rocket"));
const BY_ITSELF_COLORS = Object.keys(COLORS).filter((c) => c !== "default" && c !== "gray");

// Any number from a name, always the same one (FNV-1a).
function hash(text) {
  let h = 0x811c9dc5;
  for (const c of text) h = Math.imul(h ^ c.codePointAt(0), 0x01000193) >>> 0;
  return h;
}
export function byItself(machine) {
  const h = hash(machine);
  return { icon: BY_ITSELF[h % BY_ITSELF.length], color: BY_ITSELF_COLORS[Math.floor(h / BY_ITSELF.length) % BY_ITSELF_COLORS.length] };
}

export const colorOf = (t, name) => COLORS[name] ?? t.foreground;
export const iconPath = (name) => `mods/cswap-agents/icons/${name}.svg`;

// The icon and color of `machine` in `store`: the person's, else its own by its
// name. Null for this computer and for one that is to have none.
export function choiceOf(store, machine) {
  if (!machine) return null;
  const c = store?.[machine];
  if (c?.icon === null) return null;
  return c && ICONS.includes(c.icon) ? { icon: c.icon, color: c.color in COLORS ? c.color : byItself(machine).color } : byItself(machine);
}

// The store with `choice` for `machine`; null takes its icon away.
export const withChoice = (store, machine, choice) => ({ ...store, [machine]: { icon: choice?.icon ?? null, color: choice?.color ?? null } });

export const saveChoice = (machine, choice) => setShared(MACHINE_ICONS, withChoice(shared(MACHINE_ICONS), machine, choice));

// Nothing kept for a machine that is gone.
export function forgetChoice(machine) {
  const { [machine]: old, ...rest } = shared(MACHINE_ICONS) ?? {};
  if (old) setShared(MACHINE_ICONS, rest);
}

// The machine's icon in its color, or null. A draw of many rows reads the
// store once and passes it.
export function machineIcon(t, machine, size, store = shared(MACHINE_ICONS)) {
  const c = choiceOf(store, machine);
  return c && svg(iconPath(c.icon)).size(size).flex_none().text_color(colorOf(t, c.color));
}

// The picker's height in the Machines panel: the colors, then the icons.
const CELL = 32;
export const PICKER_H = 40 + (ICONS.length / PER_ROW) * CELL;

// The colors and the icons. `color` is the one the icons are drawn in, `icon`
// the one in use. `onColor(name, cx)`, `onIcon(name, cx)`; null for no icon.
export function iconPicker(t, { icon, color, onColor, onIcon }) {
  const swatch = (name) => div().id(`machine-color-${name}`).size(24).flex_none().flex().items_center().justify_center().rounded(6)
    .cursor_pointer().hover((s) => s.bg(t.hover)).tooltip(name[0].toUpperCase() + name.slice(1))
    .when(name === color, (el) => el.bg(t.selected))
    .on_click((_e, cx) => onColor(name, cx))
    .child(div().size(12).rounded_full().bg(colorOf(t, name)));
  const cell = (name) => div().id(`machine-icon-${name}`).size(CELL).flex_none().flex().items_center().justify_center().rounded(7)
    .cursor_pointer().hover((s) => s.bg(t.hover)).tooltip(name.replace(/-\d+$/, "").replace(/-/g, " "))
    .when(name === icon, (el) => el.bg(t.selected))
    .on_click((_e, cx) => onIcon(name, cx))
    .child(svg(iconPath(name)).size(17).flex_none().text_color(colorOf(t, color)));
  const lines = [];
  for (let i = 0; i < ICONS.length; i += PER_ROW) lines.push(ICONS.slice(i, i + PER_ROW));
  return [
    div().h(36).px(8).flex().flex_none().items_center().gap(2)
      .children(Object.keys(COLORS).map(swatch))
      .child(div().flex_1())
      .when(Boolean(icon), (el) => el.child(div().id("machine-icon-none").px(7).h(24).flex_none().flex().items_center().rounded(6)
        .text_size(11.5).text_color(t.muted).cursor_pointer().hover((s) => s.bg(t.hover).text_color(t.foreground))
        .on_click((_e, cx) => onIcon(null, cx)).child("No icon"))),
    ...lines.map((names) => div().px(8).flex().flex_none().children(names.map(cell))),
  ];
}
