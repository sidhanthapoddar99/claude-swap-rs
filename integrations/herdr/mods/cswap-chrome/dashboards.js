// The programs the footer opens over the window, and when fastgate's row
// shows. No herdr imports: node tests load it.

// Each runs in a hidden terminal of its own, by its fixed `name`. `title` and
// `note` are what the bar over it says, and `args` what the program is given.
// A running one is shown again as it was left. cswap opens on the page and
// Analytics tab it was last left on (`--last-page`), and its ✕ ends it, so
// nothing keeps fetching usage in the background. fastgate cannot be told a
// page, so its ✕ only closes the dialog (`keep`): it goes on reading its own
// status and opens where it was, until q quits it.
export const DASHBOARDS = {
  cswap: { name: "cswap-dashboard", title: "cswap", note: "accounts and usage", args: ["--last-page"] },
  fastgate: { name: "fastgate-dashboard", title: "fastgate", note: "tests and checks", args: ["tui"], keep: true },
};

// Does the footer show the fastgate row? `policy` is what cswap last said
// (`policy_json` in src/herdr_sleep.rs). Its `fastgate` has `show`, cswap's
// setting, and `path`, null when fastgate is not installed here. A cswap from
// before that says nothing, and then there is no row.
export const fastgateRow = (policy) => Boolean(policy?.fastgate?.show && policy.fastgate.path);

// The footer's height without the fastgate row, as layouts/cswap.json has it,
// and with it.
export const FOOTER_PX = 157;
const ROW_PX = 28;

// The height the footer needs, or null when it has it. A height that is not
// one of the two is a person's own, and stays.
export function footerHeight(now, row) {
  const want = FOOTER_PX + (row ? ROW_PX : 0);
  const ours = now === FOOTER_PX || now === FOOTER_PX + ROW_PX;
  return ours && now !== want ? want : null;
}
