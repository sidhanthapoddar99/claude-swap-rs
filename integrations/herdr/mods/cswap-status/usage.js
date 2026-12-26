// What the bottom bar shows of each account's usage, worked out from
// `cswap list --json` alone. No herdr imports: node tests load it.

// Data read longer ago than this is old: cswap refreshes every 10 minutes by
// default and every 2 hours at most, so three hours means no refresh ran.
export const OLD_MS = 3 * 3600 * 1000;

// A ring and the room it takes in the bar, the gap after it included, and
// the room the `+2` after the last ring needs.
export const RING_PX = 13;
export const RING_STEP = RING_PX + 6;
export const MORE_PX = 26;

// The accounts with a ring: enabled, signed in, and not hidden on cswap's
// Usage page. An account from a cswap without `enabled` counts as enabled.
// One without a key is left out, and a key only counts once; a missing name
// is the key, and a missing list of windows is empty, so drawing never throws.
export function ringed(list) {
  const seen = new Set();
  return (Array.isArray(list) ? list : [])
    .filter((a) => a && typeof a.key === "string" && !seen.has(a.key) && seen.add(a.key)
      && a.enabled !== false && a.signed_in && !(Array.isArray(a.hidden_in) && a.hidden_in.includes("usage")))
    .map((a) => ({
      ...a,
      name: typeof a.name === "string" && a.name ? a.name : a.key,
      agent: typeof a.agent === "string" ? a.agent : "",
      windows: Array.isArray(a.windows) ? a.windows : [],
    }));
}

// The accounts by agent, each agent where its first account is in cswap's
// list, which follows cswap's own agent order: [{ agent, name, color, accounts }].
export function byAgent(accounts) {
  const groups = new Map();
  for (const a of accounts) {
    if (!groups.has(a.agent)) groups.set(a.agent, { agent: a.agent, name: a.agent_name || a.agent || "Other", color: a.color ?? null, accounts: [] });
    groups.get(a.agent).accounts.push(a);
  }
  return [...groups.values()];
}

const hasData = (w) => typeof w?.used_pct === "number" && Number.isFinite(w.used_pct);

// An account's main window: the weekly one, else the first that has data.
export function mainWindow(windows) {
  const all = Array.isArray(windows) ? windows : [];
  return all.find((w) => w.kind === "weekly" && hasData(w)) ?? all.find(hasData) ?? null;
}

const time = (s) => {
  const ms = typeof s === "string" ? Date.parse(s) : NaN;
  return Number.isFinite(ms) ? ms : null;
};

// When a window resets: the expected time of an announced global reset
// while it is still ahead of `now` and before the vendor's (an estimate, so
// shown with `~`), else the vendor's own. A list read before the estimate
// passed still has it; once it passes, the vendor's time is the one again.
export function resetOf(w, now) {
  const vendor = time(w?.resets_at);
  const expected = time(w?.expected_reset?.at);
  if (expected != null && expected > now && (vendor == null || expected < vendor)) return { at: expected, expected: true };
  return { at: vendor, expected: false };
}

// The time left: days and hours from one day up (`4d 3h`, `1d 9h`, `2d 0h`),
// `9h 57m` under a day, `42m` under an hour. Never negative.
export function timeLeft(ms) {
  const m = Math.max(0, Math.floor(ms / 60000));
  const d = Math.floor(m / 1440), h = Math.floor((m % 1440) / 60), min = m % 60;
  if (d >= 1) return `${d}d ${h}h`;
  if (h > 0) return `${h}h ${String(min).padStart(2, "0")}m`;
  return `${min}m`;
}

// "5 min", "3 h", "2 d": how long ago something was read.
export function ago(ms) {
  const m = Math.max(0, Math.round(ms / 60000));
  if (m < 90) return `${m} min`;
  if (m < 2880) return `${Math.round(m / 60)} h`;
  return `${Math.floor(m / 1440)} d`;
}

// One window of one account, as the bar and the popup show it.
// `pct` is null when the use is not known. `old` is a reason when the number
// is the last one read but may be far off. `left` is the time to the reset,
// with `~` when it is an estimate, or null.
export function reading(account, w, now) {
  if (!w || !hasData(w)) {
    return { pct: null, old: null, left: null, why: account?.error ? `no usage: ${account.error}` : "no usage yet" };
  }
  const read = time(account?.fetched_at);
  // cswap puts 0% on a window whose reset passed since its last read: that
  // number is a guess, not a reading. Only the vendor's reset counts here: an
  // expected one that passed is a guess that did not come true.
  const vendor = time(w.resets_at);
  if (vendor != null && vendor <= now && (read == null || read < vendor)) {
    return { pct: null, old: null, left: null, why: "reset since the last read" };
  }
  const { at, expected } = resetOf(w, now);
  const left = at != null && at > now ? `${expected ? "~" : ""}${timeLeft(at - now)}` : null;
  const pct = Math.round(Math.min(100, Math.max(0, w.used_pct)));
  let old = null;
  if (account?.state === "stale") old = account.error ? `old: ${account.error}` : "old: the last refresh failed";
  else if (read == null) old = "old: not known when it was read";
  else if (now - read > OLD_MS) old = `read ${ago(now - read)} ago`;
  return { pct, old, left, why: null };
}

// The ring's hover: the agent and three short facts,
// `Codex · work-account · 42% · 3d 5h`.
export function hoverText(account, r) {
  const facts = r.pct == null ? [r.why] : [`${r.pct}%`, r.left ?? "no reset time", ...(r.old ? [r.old] : [])];
  return [account.agent_name ?? account.agent, account.name, ...facts].join(" \u00b7 ");
}

// The note under an account in the popup: why any of its lines is old.
export const oldNote = (lines) => lines.find((l) => l.old)?.old ?? null;

// How many rings the bar has room for, and how many are left over for `+2`.
export function fitRings(count, width) {
  if (!(width >= 0) || count * RING_STEP <= width) return { shown: count, more: 0 };
  const shown = Math.max(0, Math.floor((width - MORE_PX) / RING_STEP));
  return { shown, more: count - shown };
}

// `#rrggbb` with an opacity, as `#rrggbbaa`. Any other colour stays as it is.
export function tint(color, opacity) {
  if (!/^#[0-9a-fA-F]{6}$/.test(color ?? "")) return color;
  return color + Math.round(Math.max(0, Math.min(1, opacity)) * 255).toString(16).padStart(2, "0");
}

// A ring's two colours: the `track` (the whole circle) and the arc over it.
// Known: the track is the agent's colour at 28%, so even 0% says whose ring
// it is. Old: the same, fainter (12% and the arc at 40%), so it never looks
// fresh. Unknown: the neutral track only, no arc. `neutral` is the theme's.
export const TRACK_OPACITY = 0.28;
export const OLD_TRACK_OPACITY = 0.12;
export const OLD_ARC_OPACITY = 0.4;
export function ringColors(color, r, neutral) {
  if (r.pct == null || !color) return { track: neutral, arc: r.pct == null ? null : color ?? null };
  if (r.old) return { track: tint(color, OLD_TRACK_OPACITY), arc: tint(color, OLD_ARC_OPACITY) };
  return { track: tint(color, TRACK_OPACITY), arc: color };
}

// Where the ring's arc starts and ends, for `pct` used, in a box `size` wide
// with a stroke `stroke` wide: it starts at the top and runs clockwise.
// Past half it goes through `bottom` first: an arc whose two ends nearly meet
// is drawn as another circle. `full` asks for the whole circle.
export function ringArc(pct, size, stroke) {
  const c = size / 2, r = (size - stroke) / 2;
  const share = Math.min(100, Math.max(0, pct)) / 100;
  const angle = share * 2 * Math.PI;
  return {
    c, r,
    start: { x: c, y: c - r },
    bottom: share > 0.5 ? { x: c, y: c + r } : null,
    end: { x: c + r * Math.sin(angle), y: c - r * Math.cos(angle) },
    full: share >= 0.999,
    empty: share <= 0.001,
  };
}

// A window's name in the popup: its own label with its period, as cswap's
// Usage page writes it, else its period.
const PERIOD = { weekly: "week", session: "5h", daily: "day", monthly: "month", weekly_scoped: "wk", session_scoped: "5h" };
export function windowName(w) {
  const period = PERIOD[w?.kind] ?? "";
  const label = (w?.label ?? "").trim();
  if (!label) return period || "limit";
  if (w.kind === "weekly_scoped" || w.kind === "session_scoped") return `${label} ${period}`;
  return label;
}

// The popup's rows for one account: its main window first, then each other
// window that has data, as a thin line.
export function accountLines(account, now) {
  const main = mainWindow(account.windows);
  const lines = [{ name: main ? windowName(main) : null, main: true, ...reading(account, main, now) }];
  for (const w of account.windows ?? []) {
    if (w === main || !hasData(w)) continue;
    lines.push({ name: windowName(w), main: false, ...reading(account, w, now) });
  }
  return lines;
}

// When usage was last fetched, as cswap's dashboard says "updated 3m ago":
// the newest `fetched_at` of the enabled accounts, or null when none has one.
export function lastFetched(list) {
  let last = null;
  for (const a of Array.isArray(list) ? list : []) {
    if (!a || typeof a !== "object" || a.enabled === false) continue;
    const at = time(a.fetched_at);
    if (at != null && (last == null || at > last)) last = at;
  }
  return last;
}

// cswap's own "ago" (the dashboard's header): `just now` under 45 seconds,
// then `3m ago` to the nearest minute, `5h ago`, `2d ago`.
export function sinceText(ms) {
  const s = Math.max(0, Math.trunc(ms / 1000));
  if (s < 45) return "just now";
  if (s < 3600) return `${Math.trunc((s + 30) / 60)}m ago`;
  if (s < 86400) return `${Math.trunc(s / 3600)}h ago`;
  return `${Math.trunc(s / 86400)}d ago`;
}

// The keys `cswap refresh` says it fetched. It prints one line per account,
// `✓ <key> <name> <usage>` or `✗ <key> <name> <error>`, plain when not on a
// terminal (src/cli.rs refresh_cmd; tests/cli.rs
// refresh_prints_a_mark_and_the_key_first keeps that shape). A key cut to fit
// (`…`) confirms nothing.
export function refreshedKeys(stdout) {
  const keys = new Set();
  for (const line of String(stdout ?? "").replace(/\x1b\[[0-9;]*m/g, "").split("\n")) {
    const m = /^\u2713 (\S+)/.exec(line);
    if (m && !m[1].endsWith("\u2026")) keys.add(m[1]);
  }
  return keys;
}

// The accounts with a ring that a refresh begun at `since` did not fetch:
// cswap kept an error for them, or it neither said it fetched them
// (`confirmed`, from refreshedKeys) nor has a fetch from after the click.
// Claude Code's own answer of the last minutes counts as a fetch, and keeps
// its older `fetched_at`; the `✓` tells.
export function missedRefresh(list, since, confirmed = new Set()) {
  return ringed(list).filter((a) => a.error || !(confirmed.has(a.key) || time(a.fetched_at) >= since - 1000));
}

// The line under the popup's header after a refresh, or null when every
// account with a ring was fetched. `failed` is why cswap's refresh did not
// run or finish; `list` is cswap's answer after it, or null when that read
// failed. The numbers on screen are always cswap's last ones, so the line
// says which of them are not new. `detail` is the hover: each account and why.
export function refreshNote(failed, list, since, confirmed = new Set()) {
  const keep = "showing the last numbers";
  if (failed) return { text: `Not refreshed: ${failed}; ${keep}`, detail: failed };
  if (list == null) return { text: `Refreshed, but cswap could not be read; ${keep}`, detail: null };
  const missed = missedRefresh(list, since, confirmed);
  if (!missed.length) return null;
  const detail = missed.map((a) => `${a.name}: ${a.error ?? "not fetched"}`).join("\n");
  const all = ringed(list).length;
  if (missed.length === all) return { text: `Not refreshed: ${missed[0].error ?? "no account was fetched"}; ${keep}`, detail };
  return { text: `${missed.length} of ${all} accounts not refreshed; they show their last numbers`, detail };
}

// What an account said of its last fetch, to tell when it was asked again:
// the time of the last try, or, from a cswap that does not list it, what that
// try left behind.
export const askedMark = (a) => a?.asked_at ?? `${a?.fetched_at ?? ""} ${a?.error ?? ""}`;

// The line under the popup's header after one account's refresh, or null when
// it was fetched, or when the account's own line already says why not. `out`
// is what `cswap refresh <key>` printed: with a `✗` for the account its vendor
// did not answer, and cswap's own "the fetch failed" adds nothing.
export function oneNote(account, failed, list, out) {
  const keep = "showing its last numbers";
  if (refreshedKeys(out).has(account.key) && list == null) return { text: `${account.name} refreshed, but cswap could not be read; ${keep}`, detail: null };
  const now = list?.find((a) => a?.key === account.key);
  const asked = String(out ?? "").split("\n").some((l) => l.startsWith(`\u2717 ${account.key} `));
  const why = failed == null ? null : asked ? now?.error ?? "the fetch failed" : failed;
  if (why == null || (asked && now?.state === "stale")) return null;
  return { text: `${account.name} not refreshed: ${why}; ${keep}`, detail: why };
}

// A refresh in flight in any copy of the bar, kept in herdr's shared values
// so a reloaded bar or a second window sees it: `{ id, until }`. A claim
// past its deadline is free, so a bar that went away mid-refresh never
// wedges it.
// Each machine has its own: this computer's keeps the old key. So has each
// account refreshed alone.
export const REFRESH_KEY = "cswap-status.refresh";
export const refreshKey = (machine, account = null) => `${REFRESH_KEY}${account == null ? "" : `/${account}`}${machine ? `@${machine}` : ""}`;
export const refreshBusy = (claim, now) => typeof claim?.until === "number" && claim.until > now;

// What a `cswap list --json` answer ({ code, stdout, stderr }) gives the bar:
// `{ list }`, or `{ problem }`, one line on why there is no list. A cswap
// that does not know `--json`, answers with something other than a list,
// or lists accounts none of which has `windows`, is too old for the bar. A
// stray bad row is left to `ringed`. `machine` names where it ran, null for this computer.
export function readList(r, machine = null) {
  const where = machine ? ` on ${machine}` : "";
  const old = { problem: `cswap${where} is too old for the bar: update it there` };
  if (r?.code !== 0) {
    const err = String(r?.stderr ?? "");
    if (/unexpected argument|unrecognized|wasn't expected|unknown (option|flag)/i.test(err)) return old;
    const line = (err.trim().split("\n").pop() ?? "").trim().replace(/^Error:\s*/, "");
    return { problem: `cswap${where} failed: ${line || `code ${r?.code}`}` };
  }
  let list;
  try { list = JSON.parse(r.stdout); } catch { return old; }
  if (!Array.isArray(list) || (list.length && list.every((a) => !a || typeof a !== "object" || !("windows" in a)))) return old;
  return { list };
}
