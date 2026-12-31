// The icon and color a person gives another machine, picked in the Machines
// panel and shown after the agent's icon on each row that runs there. Kept on
// this computer by machine name, in shared(). A machine nobody picked one for
// gets one by its name, so it keeps it. icons/LICENSE.txt says where the icons
// are from. cswap-agents and cswap-status each carry this same file, since a mod
// cannot import another mod's; test/machine.test.mjs keeps the two copies equal.

import { svg } from "gpui-kit";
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
// A brand's own color, the "original" one, as Simple Icons has it. Black (Apple,
// ASUS) is null, the theme's text color, and AWS has the orange of its logo, not
// its near-black: neither would show on a dark sidebar.
const ORIGINAL = {
  apple: null, nvidia: "#76b900", asus: null, aws: "#ff9900", azure: "#0078d4", "google-cloud": "#4285f4",
  linux: "#fcc624", ubuntu: "#e95420", "raspberry-pi": "#a22846", proxmox: "#e57000", docker: "#2496ed",
  intel: "#0071c5", amd: "#ed1c24", dell: "#007db8", lenovo: "#e2231a", synology: "#b5b5b6",
};
// The colors to pick from for an icon: a brand's own comes first. Where that is
// the text color, the default would be the same one again.
export function colorsOf(icon) {
  const names = Object.keys(COLORS);
  if (!Object.hasOwn(ORIGINAL, icon)) return names;
  return ["original", ...(ORIGINAL[icon] ? names : names.filter((n) => n !== "default"))];
}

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

export const colorOf = (t, name, icon) => (name === "original" ? ORIGINAL[icon] : COLORS[name]) ?? t.foreground;
export const iconPath = (name) => `mods/cswap-agents/icons/${name}.svg`;

// The icon and color of `machine` in `store`: the person's, else its own by its
// name. Null for this computer and for one that is to have none.
export function choiceOf(store, machine) {
  if (!machine) return null;
  const c = store?.[machine];
  if (c?.icon === null) return null;
  if (!c || !ICONS.includes(c.icon)) return byItself(machine);
  const known = c.color === "default" || colorsOf(c.icon).includes(c.color);
  return { icon: c.icon, color: known ? c.color : byItself(machine).color };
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
  return c && svg(iconPath(c.icon)).size(size).flex_none().text_color(colorOf(t, c.color, c.icon));
}
