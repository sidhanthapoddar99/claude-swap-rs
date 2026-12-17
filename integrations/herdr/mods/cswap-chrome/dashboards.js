// The programs the footer opens over the window, and when fastgate's row
// shows. No herdr imports: node tests load it.

// Each runs in a hidden terminal of its own, by its fixed `name`. `title` and
// `note` are what the bar over it says, and `args` what the program is given.
export const DASHBOARDS = {
  cswap: { name: "cswap-dashboard", title: "cswap", note: "accounts and usage", args: ["dashboard", "usage"] },
  fastgate: { name: "fastgate-dashboard", title: "fastgate", note: "tests and checks", args: ["tui"] },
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
