// The programs the footer opens over the window, and when fastgate's row
// shows. No herdr imports: node tests load it.

// Each runs in a hidden terminal of its own, by its fixed `name`. `title` and
// `note` are what the bar over it says, and `argv` what runs, given the
// program's path. Each opens on the page it was last left on (`--last-page`),
// and its ✕ ends it, so nothing keeps running in the background. A fastgate
// that does not take the option ends with an error, and is then started once
// more without it, on its first page. A normal end (q) starts nothing.
export const DASHBOARDS = {
  cswap: { name: "cswap-dashboard", title: "cswap", note: "accounts and usage", argv: (bin) => [bin, "--last-page"] },
  fastgate: { name: "fastgate-dashboard", title: "fastgate", note: "tests and checks", argv: (bin) => ["sh", "-c", '"$0" tui --last-page || exec "$0" tui', bin] },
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

// How long `hc run` may take to start a dashboard, here or on another
// machine. herdr's `hc()` takes no time limit, so the footer races it.
export const HC_MS = 20000;

// One plain line for a failed `hc run --json`: its JSON error's message
// (`{ "error": { "kind", "message", "hint" } }` on stderr), else the last
// line it wrote. `offline(machine)` is true when herdr knows the machine is off.
export function hcError(stderr, machine = null, offline = () => false) {
  if (machine != null && offline(machine)) return `${machine} is off or out of reach`;
  const text = String(stderr ?? "").trim();
  let said = text;
  try {
    // JSON is never shown as it is: its message, else its kind, else nothing.
    const e = JSON.parse(text)?.error;
    said = typeof e === "string" ? e : typeof e?.message === "string" ? e.message : typeof e?.kind === "string" ? e.kind.replace(/_/g, " ") : "";
  } catch { /* not JSON */ }
  const line = (said.trim().split("\n").pop() ?? "").trim().replace(/^Error:\s*/, "");
  return line || null;
}

// The address `hc run --json` gave, with the machine in front on another
// machine (`vps/t7`), or null when its answer has none.
export function addressOf(stdout, machine = null) {
  let address;
  try { address = JSON.parse(stdout)?.address; } catch { return null; }
  if (typeof address !== "string" || !address.trim()) return null;
  return machine != null && !address.includes("/") ? `${machine}/${address}` : address;
}
