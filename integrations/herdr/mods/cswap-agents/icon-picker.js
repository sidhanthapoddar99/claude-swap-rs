// The picker of a machine's icon and color, in the Machines panel: first the
// icons, all in the text's color, then the picked one in each color.

import { div, svg } from "gpui-kit";
import { ICONS, PER_ROW, colorOf, colorsOf, iconPath } from "./machine-icons.js";

const CELL = 32;
// The height of the icons, the taller of the two.
export const PICKER_H = (ICONS.length / PER_ROW) * CELL;

const words = (name) => name.replace(/-\d+$/, "").replace(/-/g, " ");
const rowsOf = (names, n) => Array.from({ length: Math.ceil(names.length / n) }, (_, i) => names.slice(i * n, (i + 1) * n));
const cell = (t, id, tip, on, press) => div().id(id).flex_none().flex().items_center().justify_center().rounded(7)
  .cursor_pointer().hover((s) => s.bg(t.hover)).tooltip(tip)
  .when(on, (el) => el.bg(t.selected))
  .on_click((_e, cx) => press(cx));

// Every icon; `icon` is the one in use. `pick(name, cx)`.
export const iconRows = (t, icon, pick) => rowsOf(ICONS, PER_ROW).map((names) => div().px(8).flex().flex_none()
  .children(names.map((name) => cell(t, `machine-icon-${name}`, words(name), name === icon, (cx) => pick(name, cx)).size(CELL)
    .child(svg(iconPath(name)).size(17).flex_none().text_color(t.foreground)))));

// `icon` in every color, in two rows, a brand's own color first; `color` is the
// one in use. `pick(name, cx)`.
export function colorRows(t, icon, color, pick) {
  const colors = colorsOf(icon);
  const n = Math.ceil(colors.length / 2);
  return rowsOf(colors, n).map((names) => div().px(8).flex().flex_none()
    .children(names.map((name) => cell(t, `machine-color-${name}`, name === "original" ? "original color" : name, name === color, (cx) => pick(name, cx))
      .w((PER_ROW * CELL) / n).h(52)
      .child(svg(iconPath(icon)).size(24).flex_none().text_color(colorOf(t, name, icon))))));
}
