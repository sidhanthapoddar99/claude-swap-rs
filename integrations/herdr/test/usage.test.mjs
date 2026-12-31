import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import {
  MORE_PX, OLD_MS, RING_STEP, accountLines, oldNote, ringColors, tint, ago, byAgent, fitRings, hoverText, mainWindow, reading, resetOf, ringArc, ringed, timeLeft, windowName,
  lastFetched, missedRefresh, refreshNote, sinceText, refreshedKeys, refreshBusy, refreshKey, readList, REFRESH_KEY,
} from "../mods/cswap-status/usage.js";

const NOW = Date.parse("2026-12-19T12:00:00Z");
const iso = (ms) => new Date(ms).toISOString();
const H = 3600 * 1000, D = 24 * H;

// An account as `cswap list --json` writes it, made up.
const account = (over = {}) => ({
  key: "codex-1", agent: "codex", agent_name: "Codex", color: "#10a37f", name: "work-account",
  enabled: true, signed_in: true, hidden_in: [], state: "ready", error: null,
  fetched_at: iso(NOW - 5 * 60000),
  windows: [{ kind: "weekly", label: "week", used_pct: 42, resets_at: iso(NOW + 3 * D + 2 * H), expected_reset: null, window_secs: 604800 }],
  ...over,
});

test("a ring for each account that is enabled, signed in and on the Usage page", () => {
  const list = [
    account({ key: "a" }),
    account({ key: "off", enabled: false }),
    account({ key: "out", signed_in: false }),
    account({ key: "hid", hidden_in: ["usage"] }),
    account({ key: "elsewhere", hidden_in: ["resets", "analytics"] }),
    account({ key: "old-cswap", enabled: undefined }),
  ];
  assert.deepEqual(ringed(list).map((a) => a.key), ["a", "elsewhere", "old-cswap"]);
  assert.deepEqual(ringed(null), []);
  assert.deepEqual(ringed({ error: "x" }), []);
});

test("accounts go by agent, in the order cswap lists the agents", () => {
  const groups = byAgent([
    account({ key: "c1", agent: "claude", agent_name: "Claude Code", color: "#d97757" }),
    account({ key: "x1" }),
    account({ key: "c2", agent: "claude", agent_name: "Claude Code", color: "#d97757" }),
  ]);
  assert.deepEqual(groups.map((g) => [g.name, g.color, g.accounts.map((a) => a.key)]), [
    ["Claude Code", "#d97757", ["c1", "c2"]],
    ["Codex", "#10a37f", ["x1"]],
  ]);
  // A cswap without the names still groups, by the agent's id.
  assert.equal(byAgent([account({ agent_name: undefined, color: undefined })])[0].name, "codex");
});

test("the main window is the weekly one, else the first that has data", () => {
  const five = { kind: "session", label: "5h", used_pct: 18 };
  const week = { kind: "weekly", label: "week", used_pct: 60 };
  const scoped = { kind: "weekly_scoped", label: "Gemini", used_pct: 73 };
  assert.equal(mainWindow([five, week]), week);
  assert.equal(mainWindow([scoped, five]), scoped);
  assert.equal(mainWindow([{ kind: "weekly", used_pct: null }, five]), five);
  assert.equal(mainWindow([]), null);
  assert.equal(mainWindow(undefined), null);
});

test("time left: days and hours from a day up, then 9h 57m, 42m, and never below nothing", () => {
  assert.equal(timeLeft(4 * D + 3 * H + 59 * 60000), "4d 3h");
  assert.equal(timeLeft(3 * D + 5 * H), "3d 5h");
  assert.equal(timeLeft(2 * D), "2d 0h");
  assert.equal(timeLeft(D + 9 * H + 30 * 60000), "1d 9h");
  assert.equal(timeLeft(D), "1d 0h");
  assert.equal(timeLeft(D - 60000), "23h 59m");
  assert.equal(timeLeft(9 * H + 57 * 60000), "9h 57m");
  assert.equal(timeLeft(3 * H + 7 * 60000), "3h 07m");
  assert.equal(timeLeft(42 * 60000 + 30000), "42m");
  assert.equal(timeLeft(-5000), "0m");
  assert.equal(ago(5 * 60000), "5 min");
  assert.equal(ago(5 * H), "5 h");
  assert.equal(ago(3 * D), "3 d");
});

test("the reset is the expected one when cswap has it, marked with ~", () => {
  const vendor = iso(NOW + 4 * D), expected = iso(NOW + 30 * H);
  assert.deepEqual(resetOf({ resets_at: vendor, expected_reset: null }, NOW), { at: NOW + 4 * D, expected: false });
  assert.deepEqual(resetOf({ resets_at: vendor, expected_reset: { id: 1, at: expected } }, NOW), { at: NOW + 30 * H, expected: true });
  // A cswap from before the field has no `expected_reset` at all.
  assert.deepEqual(resetOf({ resets_at: vendor }, NOW), { at: NOW + 4 * D, expected: false });
  const a = account();
  a.windows[0].expected_reset = { id: 2, at: expected };
  const r = reading(a, a.windows[0], NOW);
  assert.equal(r.left, "~1d 6h");
  assert.equal(hoverText(a, r), "Codex \u00b7 work-account \u00b7 42% \u00b7 ~1d 6h");
});

test("an expected reset that passed gives way to the vendor's, and erases nothing", () => {
  // Read at 11:55 with 75% used; the estimate was 12:00:30, the vendor's is 4 days on.
  const a = account({
    fetched_at: iso(NOW - 5 * 60000),
    windows: [{ kind: "weekly", label: "week", used_pct: 75, resets_at: iso(NOW + 4 * D), expected_reset: { id: 1, at: iso(NOW + 30000) } }],
  });
  const w = a.windows[0];
  assert.deepEqual(resetOf(w, NOW), { at: NOW + 30000, expected: true });
  // 12:00:31, before cswap is read again: still 75%, now to the vendor's time.
  const after = NOW + 31000;
  assert.deepEqual(resetOf(w, after), { at: NOW + 4 * D, expected: false });
  assert.deepEqual(reading(a, w, after), { pct: 75, old: null, left: "3d 23h", why: null });
  // An estimate after the vendor's own reset is not used.
  assert.deepEqual(resetOf({ resets_at: iso(NOW + H), expected_reset: { id: 2, at: iso(NOW + 2 * H) } }, NOW), { at: NOW + H, expected: false });
});

test("a fresh reading has its % and time; the hover names the agent and three facts", () => {
  const a = account();
  const r = reading(a, mainWindow(a.windows), NOW);
  assert.deepEqual(r, { pct: 42, old: null, left: "3d 2h", why: null });
  assert.equal(hoverText(a, r), "Codex \u00b7 work-account \u00b7 42% \u00b7 3d 2h");
});

test("no data is unknown, never 0%", () => {
  const none = account({ windows: [] });
  const r = reading(none, mainWindow(none.windows), NOW);
  assert.equal(r.pct, null);
  assert.equal(hoverText(none, r), "Codex \u00b7 work-account \u00b7 no usage yet");
  const failed = account({ windows: [], state: "stale", error: "token expired" });
  assert.equal(reading(failed, null, NOW).why, "no usage: token expired");
  // cswap writes 0% for a window whose reset passed after its last read.
  const rolled = account({ fetched_at: iso(NOW - 2 * D), windows: [{ kind: "weekly", used_pct: 0, resets_at: iso(NOW - D) }] });
  const rr = reading(rolled, rolled.windows[0], NOW);
  assert.equal(rr.pct, null);
  assert.equal(rr.why, "reset since the last read");
  // Read after the reset passed: that 0% is a reading.
  const read = account({ fetched_at: iso(NOW - H), windows: [{ kind: "weekly", used_pct: 0, resets_at: iso(NOW - 2 * H) }] });
  assert.deepEqual(reading(read, read.windows[0], NOW), { pct: 0, old: null, left: null, why: null });
});

test("old data keeps its number but says it is old", () => {
  const stale = account({ state: "stale", error: "token expired" });
  assert.equal(reading(stale, stale.windows[0], NOW).old, "old: token expired");
  const late = account({ fetched_at: iso(NOW - OLD_MS - 60000) });
  const r = reading(late, late.windows[0], NOW);
  assert.equal(r.pct, 42);
  assert.equal(r.old, "read 3 h ago");
  assert.equal(hoverText(late, r), "Codex \u00b7 work-account \u00b7 42% \u00b7 3d 2h \u00b7 read 3 h ago");
  const fresh = account({ fetched_at: iso(NOW - OLD_MS + 60000) });
  assert.equal(reading(fresh, fresh.windows[0], NOW).old, null);
  assert.equal(reading(account({ fetched_at: null }), account().windows[0], NOW).old, "old: not known when it was read");
});

test("the ring's arc starts at the top and runs clockwise, by the share used", () => {
  const near = (a, b) => assert.ok(Math.abs(a - b) < 1e-9, `${a} != ${b}`);
  const quarter = ringArc(25, 14, 2);
  assert.deepEqual([quarter.c, quarter.r], [7, 6]);
  assert.deepEqual(quarter.start, { x: 7, y: 1 });
  near(quarter.end.x, 13); near(quarter.end.y, 7);
  assert.equal(quarter.bottom, null);
  const most = ringArc(75, 14, 2);
  near(most.end.x, 1); near(most.end.y, 7);
  // Past half, through the bottom: one arc whose ends nearly meet draws wrong.
  assert.deepEqual(most.bottom, { x: 7, y: 13 });
  const nearly = ringArc(99, 14, 2);
  assert.deepEqual(nearly.bottom, { x: 7, y: 13 });
  assert.equal(nearly.full, false);
  assert.equal(ringArc(50, 14, 2).bottom, null);
  assert.equal(ringArc(100, 14, 2).full, true);
  assert.equal(ringArc(140, 14, 2).full, true);
  assert.equal(ringArc(0, 14, 2).empty, true);
  assert.equal(ringArc(-3, 14, 2).empty, true);
  assert.equal(ringArc(42, 14, 2).empty, false);
});

test("a known ring's track is its agent's colour; unknown is grey; old is fainter", () => {
  const a = account();
  assert.equal(tint("#10a37f", 0.28), "#10a37f47");
  assert.equal(tint("#10a37f", 1), "#10a37fff");
  assert.equal(tint("#10a37f", 0), "#10a37f00");
  assert.equal(tint("graphite", 0.5), "graphite", "only #rrggbb takes an opacity");
  // 0% still says whose ring it is.
  const zero = account({ windows: [{ kind: "weekly", used_pct: 0, resets_at: iso(NOW + D) }] });
  assert.deepEqual(ringColors(a.color, reading(zero, zero.windows[0], NOW), "#333333"), { track: "#10a37f47", arc: "#10a37f" });
  assert.deepEqual(ringColors(a.color, reading(a, a.windows[0], NOW), "#333333"), { track: "#10a37f47", arc: "#10a37f" });
  // Unknown: the neutral track, no arc.
  assert.deepEqual(ringColors(a.color, reading(account({ windows: [] }), null, NOW), "#333333"), { track: "#333333", arc: null });
  // Old: both fainter than fresh, still the agent's colour.
  const late = account({ fetched_at: iso(NOW - OLD_MS - 60000) });
  const old = ringColors(late.color, reading(late, late.windows[0], NOW), "#333333");
  assert.deepEqual(old, { track: "#10a37f1f", arc: "#10a37f66" });
  const stale = account({ state: "stale", windows: [{ kind: "weekly", used_pct: 0, resets_at: iso(NOW + D) }] });
  assert.equal(ringColors(stale.color, reading(stale, stale.windows[0], NOW), "#333333").track, "#10a37f1f");
  // A cswap without colours: the neutral track and the theme's arc.
  assert.deepEqual(ringColors(null, reading(a, a.windows[0], NOW), "#333333"), { track: "#333333", arc: null });
});

test("a narrow bar drops rings from the end and counts them in +N", () => {
  assert.deepEqual(fitRings(5, 5 * RING_STEP), { shown: 5, more: 0 });
  assert.deepEqual(fitRings(5, 5 * RING_STEP - 1), { shown: Math.floor((5 * RING_STEP - 1 - MORE_PX) / RING_STEP), more: 5 - Math.floor((5 * RING_STEP - 1 - MORE_PX) / RING_STEP) });
  assert.deepEqual(fitRings(5, 2 * RING_STEP + MORE_PX), { shown: 2, more: 3 });
  assert.deepEqual(fitRings(5, 10), { shown: 0, more: 5 });
  assert.deepEqual(fitRings(0, 0), { shown: 0, more: 0 });
  // Not measured yet: the first frame draws none, then the right number.
  assert.deepEqual(fitRings(3, 0), { shown: 0, more: 3 });
});

test("malformed accounts never throw, and an account without a key is left out", () => {
  const list = [
    account({ key: "a", hidden_in: {} }),
    account({ key: "b", hidden_in: "usage" }),
    account({ key: undefined }),
    account({ key: "c", name: undefined, windows: null }),
    account({ key: "a", name: "twice" }),
    account({ key: "d", agent: undefined, agent_name: undefined }),
    null, 7, "x",
  ];
  const rings = ringed(list);
  assert.deepEqual(rings.map((a) => [a.key, a.name]), [["a", "work-account"], ["b", "work-account"], ["c", "c"], ["d", "work-account"]]);
  assert.deepEqual(rings[2].windows, []);
  assert.equal(reading(rings[2], mainWindow(rings[2].windows), NOW).why, "no usage yet");
  assert.deepEqual(byAgent(rings).map((g) => g.name), ["Codex", "Other"]);
});

test("an account's note says why any of its lines is old, not only the first", () => {
  const a = account({
    fetched_at: iso(NOW - 5 * H),
    windows: [
      { kind: "weekly", label: "week", used_pct: 0, resets_at: iso(NOW - H) },
      { kind: "session", label: "5h", used_pct: 40, resets_at: iso(NOW + 2 * H) },
    ],
  });
  const lines = accountLines(a, NOW);
  assert.equal(lines[0].why, "reset since the last read");
  assert.equal(lines[1].old, "read 5 h ago");
  assert.equal(oldNote(lines), "read 5 h ago");
  assert.equal(oldNote(accountLines(account(), NOW)), null);
});

test("the popup: the main window first, then a thin line for each other one", () => {
  const a = account({
    windows: [
      { kind: "weekly_scoped", label: "Gemini", used_pct: 73, resets_at: iso(NOW + 9 * H + 57 * 60000) },
      { kind: "weekly_scoped", label: "Claude & GPT", used_pct: null, resets_at: null },
      { kind: "session_scoped", label: "Gemini", used_pct: 18, resets_at: iso(NOW + 3 * H + 37 * 60000), expected_reset: { id: 4, at: iso(NOW + 2 * H) } },
    ],
  });
  const lines = accountLines(a, NOW);
  assert.deepEqual(lines.map((l) => [l.name, l.main, l.pct, l.left]), [
    ["Gemini wk", true, 73, "9h 57m"],
    ["Gemini 5h", false, 18, "~2h 00m"],
  ]);
  assert.deepEqual(accountLines(account({ windows: [] }), NOW).map((l) => [l.main, l.pct, l.why]), [[true, null, "no usage yet"]]);
  assert.equal(windowName({ kind: "weekly", label: "week" }), "week");
  assert.equal(windowName({ kind: "session", label: "" }), "5h");
  assert.equal(windowName({ kind: "other" }), "limit");
});

// ---- the refresh button --------------------------------------------------------

test("the time since the last fetch reads like cswap's dashboard", () => {
  const S = 1000;
  assert.equal(sinceText(0), "just now");
  assert.equal(sinceText(44 * S), "just now");
  assert.equal(sinceText(45 * S), "1m ago");
  assert.equal(sinceText(89 * S), "1m ago");
  assert.equal(sinceText(90 * S), "2m ago");
  assert.equal(sinceText(3 * 60 * S), "3m ago");
  assert.equal(sinceText(3599 * S), "60m ago");
  assert.equal(sinceText(3600 * S), "1h ago");
  assert.equal(sinceText(5 * H + 59 * 60 * S), "5h ago");
  assert.equal(sinceText(2 * D + 3 * H), "2d ago");
  assert.equal(sinceText(-5 * S), "just now", "a clock a little ahead");
});

test("the last fetch is the newest of the enabled accounts", () => {
  const list = [
    account({ key: "a", fetched_at: iso(NOW - 9 * 60000) }),
    account({ key: "b", fetched_at: iso(NOW - 3 * 60000) }),
    account({ key: "c", fetched_at: iso(NOW - 60000), enabled: false }),
    account({ key: "d", fetched_at: null }),
    null,
  ];
  assert.equal(lastFetched(list), NOW - 3 * 60000);
  assert.equal(lastFetched([]), null);
  assert.equal(lastFetched({ not: "a list" }), null);
});

test("a refresh that fetched every account has no note", () => {
  const since = NOW - 20000;
  const fresh = (key) => account({ key, fetched_at: iso(NOW - 5000) });
  assert.equal(refreshNote(null, [fresh("a"), fresh("b")], since), null);
  // Accounts without a ring do not count: disabled, signed out, hidden.
  const others = [account({ key: "x", enabled: false, fetched_at: iso(NOW - D) }), account({ key: "y", signed_in: false, fetched_at: null })];
  assert.equal(refreshNote(null, [fresh("a"), ...others], since), null);
});

test("a refresh that failed says so and never claims new numbers", () => {
  const since = NOW - 20000;
  const fresh = account({ key: "a", name: "work", fetched_at: iso(NOW - 5000) });
  const failedOne = account({ key: "b", name: "home", fetched_at: iso(NOW - 2 * H), error: "rate limited", state: "stale" });
  const silent = account({ key: "c", name: "side", fetched_at: iso(NOW - 2 * H) });
  // Some accounts.
  const some = refreshNote(null, [fresh, failedOne, silent], since);
  assert.equal(some.text, "2 of 3 accounts not refreshed; they show their last numbers");
  assert.equal(some.detail, "home: rate limited\nside: not fetched");
  assert.deepEqual(missedRefresh([fresh, failedOne, silent], since).map((a) => a.key), ["b", "c"]);
  // Every account.
  assert.equal(refreshNote(null, [failedOne, silent], since).text, "Not refreshed: rate limited; showing the last numbers");
  assert.equal(refreshNote(null, [silent], since).text, "Not refreshed: no account was fetched; showing the last numbers");
  // cswap itself failed, or could not be read after.
  assert.equal(refreshNote("no answer in 90 s", [fresh], since).text, "Not refreshed: no answer in 90 s; showing the last numbers");
  assert.equal(refreshNote(null, null, since).text, "Refreshed, but cswap could not be read; showing the last numbers");
});

// What `cswap refresh` printed, piped, in tests/cli.rs
// refresh_prints_a_mark_and_the_key_first: that test holds the same shape.
const REFRESH_OUT =
  "\u2717 claude-0   root               offline (CSWAP_OFFLINE is set)\n" +
  "\u2717 codex-0    root               offline (CSWAP_OFFLINE is set)\n" +
  "\u2713 agy-0      root               \u2500\u2500\u2500\u2500\u2500\u2500\u2500\u2500\u2500\u2500\u2500\u2500   0%  has reset   \n" +
  "\u2713 agy-1      agy-work           \u2500\u2500\u2500\u2500\u2500\u2500\u2500\u2500\u2500\u2500\u2500\u2500   0%  has reset   \n";

test("the keys cswap refresh says it fetched, from its real output", () => {
  assert.deepEqual([...refreshedKeys(REFRESH_OUT)], ["agy-0", "agy-1"]);
  // In colour, as on a terminal, it reads the same.
  const coloured = REFRESH_OUT.replace(/^(\u2713|\u2717)/gm, "\x1b[32m$1\x1b[0m");
  assert.deepEqual([...refreshedKeys(coloured)], ["agy-0", "agy-1"]);
  // A key cut to fit says nothing about which account it was.
  assert.deepEqual([...refreshedKeys("\u2713 claude-10\u2026 long-name  42%\n")], []);
  assert.deepEqual([...refreshedKeys(""), ...refreshedKeys(null), ...refreshedKeys("No signed-in account to refresh.\n")], []);
});

test("an account cswap fetched from Claude Code's own fresh answer is not missed", () => {
  const since = NOW - 20000;
  // Claude Code asked 3 minutes ago; cswap used that answer and its time.
  const claude = account({ key: "claude-1", agent: "claude", name: "cc-work", fetched_at: iso(NOW - 3 * 60000) });
  const fresh = account({ key: "codex-1", fetched_at: iso(NOW - 5000) });
  assert.equal(refreshNote(null, [claude, fresh], since, new Set(["claude-1", "codex-1"])), null);
  // Without its ✓ it is still missed: nothing says it was fetched.
  assert.equal(refreshNote(null, [claude, fresh], since, new Set(["codex-1"])).text, "1 of 2 accounts not refreshed; they show their last numbers");
  // A ✓ never hides an error cswap kept.
  const failed = { ...claude, error: "rate limited" };
  assert.deepEqual(missedRefresh([failed], since, new Set(["claude-1"])).map((a) => a.key), ["claude-1"]);
});

test("a refresh claim is busy until its deadline", () => {
  assert.equal(refreshBusy(null, NOW), false);
  assert.equal(refreshBusy({ id: "x", until: NOW + 1 }, NOW), true);
  assert.equal(refreshBusy({ id: "x", until: NOW }, NOW), false);
  assert.equal(refreshBusy({ id: "x" }, NOW), false);
});

test("each machine has its own refresh claim; this computer keeps the old key", () => {
  assert.equal(refreshKey(null), REFRESH_KEY);
  assert.equal(refreshKey(null), "cswap-status.refresh");
  assert.equal(refreshKey("vps"), "cswap-status.refresh@vps");
  assert.notEqual(refreshKey("vps"), refreshKey("lab"));
});

test("a list answer gives the accounts, or one line on why not", () => {
  const rows = [{ key: "a", windows: [] }];
  assert.deepEqual(readList({ code: 0, stdout: JSON.stringify(rows), stderr: "" }, "vps"), { list: rows });
  assert.deepEqual(readList({ code: 0, stdout: "[]", stderr: "" }, "vps"), { list: [] });
  // A stray bad row is ringed()'s to leave out, not a reason to drop the list.
  assert.deepEqual(readList({ code: 0, stdout: JSON.stringify([...rows, { key: 1 }]), stderr: "" }).list.length, 2);
  // Too old: no --json, not a list, or accounts without windows.
  const old = { problem: "cswap on vps is too old for the bar: update it there" };
  assert.deepEqual(readList({ code: 2, stdout: "", stderr: "error: unexpected argument '--json' found\n\nUsage: cswap list" }, "vps"), old);
  assert.deepEqual(readList({ code: 0, stdout: "work  claude  ready", stderr: "" }, "vps"), old);
  assert.deepEqual(readList({ code: 0, stdout: "{}", stderr: "" }, "vps"), old);
  assert.deepEqual(readList({ code: 0, stdout: JSON.stringify([{ key: "a", name: "a" }]), stderr: "" }, "vps"), old);
  // Any other failure: its last line, never a stack.
  assert.deepEqual(readList({ code: 1, stdout: "", stderr: "thread 'main' panicked\nError: the registry is locked\n" }, "vps"),
    { problem: "cswap on vps failed: the registry is locked" });
  assert.deepEqual(readList({ code: 3, stdout: "", stderr: "" }), { problem: "cswap failed: code 3" });
});

// ---- the mod's source --------------------------------------------------------

const read = (path) => readFileSync(new URL(path, import.meta.url), "utf8");

test("the bottom bar is cswap-status, and it ships with the layout", () => {
  const layout = JSON.parse(read("../layouts/cswap.json"));
  const find = (n, id) => n?.id === id ? n : (n?.children ?? []).map((c) => find(c, id)).find(Boolean);
  assert.deepEqual(find(layout, "status").content, { mod: "cswap-status" });
  const files = JSON.parse(read("../manifest.json")).files;
  for (const f of ["main.js", "mod.json", "usage.js", "machine.js", "refresh.svg"]) assert.ok(files.includes(`mods/cswap-status/${f}`), f);
  assert.ok(files.includes("mods/cswap-chrome/machine.js"));
});

test("only the refresh buttons and the command ask a vendor; everything else reads cswap's files", () => {
  const main = read("../mods/cswap-status/main.js");
  // Every program runs through machine.js, here or on the shown machine.
  // hc only says which machines there are.
  assert.equal([...main.matchAll(/\bhc\(/g)].length, 1);
  assert.match(main, /\bhc\(\["machine", "ls", "--json"\]\)/);
  assert.doesNotMatch(main, /\bexec\(|\["usage"/);
  const calls = [...main.matchAll(/\.run\(\s*[^,]+,\s*(\[[^\]]*\])/g)].map((m) => m[1]);
  assert.deepEqual(calls, ['["list", "--json"]']);
  // `cswap refresh` runs in one place, for all or for the one account given.
  assert.equal([...main.matchAll(/\.run\(/g)].length, 2);
  assert.match(main, /\.run\(machine, account == null \? \["refresh"\] : \["refresh", account\], REFRESH_MS\)/);
  const machine = read("../mods/cswap-status/machine.js");
  const execs = [...machine.matchAll(/exec\(\s*[^,]+,\s*(\[[^\]]*\]|args)/g)].map((m) => m[1]);
  assert.deepEqual(execs, ['["--version"]', '["-c", FIND]', "args"]);
  // refresh() and refreshOne() call it. The header's button and the
  // "cswap-status.refresh" command call the first, an account's button the
  // second, and a button calls either only on a click.
  assert.equal([...main.matchAll(/this\.fetch\(/g)].length, 2);
  assert.equal([...main.matchAll(/this\.refresh\(/g)].length, 2);
  assert.equal([...main.matchAll(/this\.refreshOne\(/g)].length, 1);
  assert.match(main, /"cswap-usage-refresh", .*\(cx\) => this\.refresh\(cx, machine\)\);/);
  assert.match(main, /`cswap-usage-refresh-\$\{a\.key\}`, .*\(cx\) => this\.refreshOne\(cx, a, machine\), t\.dim\)/);
  assert.match(main, /on_click\(\(_e, cx\) => press\(cx\)\)/);
  assert.equal([...main.matchAll(/press\(/g)].length, 1);
  assert.match(main, /command === "refresh"\) \{\n\s+this\.openAt = this\.machine;\n\s+this\.open \|\|= Boolean\(this\.slot\(\)\.drawn\);\n\s+this\.refresh\(cx\);/);
  // Off the render path: the read starts in init, a timer, a popup opening,
  // and after a draw that found another machine in the bar (follow).
  const render = main.slice(main.indexOf("  render(cx) {"), main.indexOf("  // One account's ring:"));
  assert.ok(render.length > 100);
  assert.doesNotMatch(render, /read\(|exec\(|refresh\(|refreshOne\(|fetch\(/);
  const follow = main.slice(main.indexOf("  follow(cx, machine) {"), main.indexOf("  // Why this machine's rings"));
  assert.match(follow, /await cx\.sleep\(1\);[\s\S]*this\.read\(cx, machine\)/);
  assert.match(main, /cx\.timer\.every\(READ_MS/);
  assert.match(main, /const READ_MS = 60000;/);
});
