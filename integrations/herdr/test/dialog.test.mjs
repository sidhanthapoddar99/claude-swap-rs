// The Restore dialog and the footer at work, with stand-ins for herdr, its
// elements and cswap: what is asked, what is kept, and what a click does.
import { test, beforeEach } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { DASHBOARDS, addressOf, hcError } from "../mods/cswap-chrome/dashboards.js";

// ---------------------------------------------------------------- stand-ins
// An element takes every style call and keeps what a test looks at.
class Element {
  constructor() { this.kids = []; this.key = undefined; this.click = undefined; }
  id(v) { this.key = v; return this; }
  on_click(f) { this.click = f; return this; }
  child(x) { this.kids.push(x); return this; }
  children(xs) { this.kids.push(...xs); return this; }
  when(on, f) { return on ? f(this) : this; }
}
const element = () => {
  const el = new Proxy(new Element(), { get: (o, k) => (k in o || typeof k === "symbol" ? o[k] : k === "then" ? undefined : () => el) });
  for (const m of ["id", "on_click", "child", "children", "when"]) {
    const own = Element.prototype[m];
    el[m] = (...a) => { const r = own.apply(el, a); return m === "when" ? r : el; };
  }
  return el;
};
const H = (globalThis.herdrStandIn = { store: new Map(), toasts: [], exec: null, props: null, element, View: class {} });
const herdr = {
  shared: "(k) => H.store.get(k)",
  setShared: "(k, v) => { v == null ? H.store.delete(k) : H.store.set(k, structuredClone(v)); }",
  notify: "(n) => { H.toasts.push(n); }",
  exec: "(...a) => H.exec(...a)",
  home: "() => '/home/me'", props: "() => H.props", checking: "() => false", spaces: "() => H.spaces ?? []", machines: "() => H.machines ?? []",
  agents: "() => []", panes: "() => []", terminals: "() => H.terminals", layout: "() => H.layout", updates: "() => ({ app: {} })",
  theme: "() => new Proxy({}, { get: () => '#000000' })",
  // What these were asked, in order.
  hc: "(args) => { H.did.push(['hc', ...args]); return H.hc(args); }",
  run: "(name, args) => { H.did.push([name, args]); return null; }",
  openOverlay: "(spec) => { H.did.push(['open', spec]); return `o${H.did.length}`; }",
  closeOverlay: "(id) => { H.did.push(['close', id]); return null; }",
};
for (const name of ["focused", "layoutOptions", "nextCommand", "readTextFile", "setAgentOrder", "settings", "window", "writeTextFile"]) herdr[name] = "() => null";
const exportsOf = (all) => `const H = globalThis.herdrStandIn;\n${Object.entries(all).map(([k, v]) => `export const ${k} = ${v};`).join("\n")}`;
const el = "() => H.element()";
const sources = {
  herdr: exportsOf(herdr),
  "gpui-kit": exportsOf({ div: el, svg: "(src) => Object.assign(H.element(), { src })", image: el, View: "H.View" }),
  "gpui-base": exportsOf({ v_flex: el, h_flex: el, InputState: "class {}", Input: "class {}", ScrollHandle: "class {}" }),
};
registerHooks({
  resolve: (name, ctx, next) => (name in sources ? { url: `standin:${name}`, shortCircuit: true } : next(name, ctx)),
  load: (url, ctx, next) => (url.startsWith("standin:") ? { format: "module", source: sources[url.slice(8)], shortCircuit: true } : next(url, ctx)),
});
const dialog = await import("../mods/cswap-agents/restore.js");
const { default: List } = await import("../mods/cswap-agents/main.js");
const { default: Footer } = await import("../mods/cswap-chrome/main.js");

// A call's cx. A long sleep ends when the test says so (`late`).
const late = [];
const cx = {
  spawn: (f) => { f(cx); },
  sleep: (ms) => (ms < 100 ? Promise.resolve() : new Promise((r) => late.push(r))),
  notify() {},
  timer: { after: (_ms, f) => { setImmediate(() => f(cx)); }, every: () => ({ cancel() {} }) },
};
const settle = async () => { for (let i = 0; i < 12; i++) await new Promise(setImmediate); };
const theme = new Proxy({}, { get: () => "#000000" });
const ok = (v) => ({ code: 0, stdout: JSON.stringify(v), stderr: "" });
const POLICY = { auto_sleep_minutes: 30, keep_pinned_awake: true, restore_asleep: true };
const OFF = { auto_sleep_minutes: 0, keep_pinned_awake: false, restore_asleep: false };
const row = (terminal, extra = {}) => ({ terminal, session: `s-${terminal}`, agent: "claude", agent_name: "Claude Code", account: "work", did: "run", there: null, why: null, active_at: 1, ...extra });
const plan = (...terminals) => ok({ saved_at: 1, now: 2, terminals });

// A dialog over a stand-in cswap: `answers.policy`, `.plan` and `.restore`
// are what it says; `calls` what it was asked.
function open(answers) {
  const calls = [];
  const cswap = async (args) => {
    calls.push(args.join(" "));
    const a = args[1] === "sleep-policy" ? answers.policy ?? ok(POLICY) : args.includes("--dry-run") ? answers.plan : args.includes("--dismiss") ? answers.dismiss : answers.restore;
    return typeof a === "function" ? a(args) : a;
  };
  const view = {};
  dialog.initRestoreDialog(view, cx, { cswap });
  const draw = () => dialog.restoreDialog(view, theme, cx);
  // The agents list: it takes the request and does the work.
  const list = () => {
    const job = H.store.get(dialog.RESTORE);
    H.store.delete(dialog.RESTORE);
    return dialog.runRestore(job, cx, { cswap, room: 0 });
  };
  return { view, calls, draw, list };
}
const all = (el, out = []) => {
  if (el instanceof Element) { out.push(el); for (const k of el.kids) all(k, out); }
  return out;
};
const byId = (el, id) => all(el).find((e) => e.key === id);
const texts = (el) => all(el).flatMap((e) => e.kids.filter((k) => typeof k === "string"));
const click = (el, id) => byId(el, id).click({}, cx);

beforeEach(() => { H.spaces = undefined; H.machines = undefined; H.props = { restore: true, overlay: 1 }; H.terminals = []; H.layout = null; H.did = []; H.hc = null; H.store.clear(); H.toasts.length = 0; late.length = 0; const kept = new Map(); globalThis.localStorage = { getItem: (k) => kept.get(k) ?? null, setItem: (k, v) => { kept.set(k, v); } }; });

// -------------------------------------------------------------------- tests
test("Back asleep starts as cswap has it now, not as the last save had it", async () => {
  H.store.set("cswap.sleep.policy", POLICY);
  const d = open({ policy: ok(OFF), plan: plan(row("t7")) });
  await settle();
  assert.deepEqual(d.calls, ["herdr sleep-policy --json", "herdr restore --dry-run --json"]);
  assert.deepEqual(H.store.get("cswap.sleep.policy"), OFF);
  assert.equal(texts(d.draw()).includes("Back asleep"), true);
  // A choice made here stays, whatever the settings say.
  click(d.draw(), "cswap-restore-asleep");
  await settle();
  click(d.draw(), "cswap-restore-reload");
  await settle();
  assert.equal(d.calls.at(-1), "herdr restore --dry-run --json --asleep");
});

test("a restore outlives the dialog: the pins move and the toast shows", async () => {
  H.store.set("cswap.pins", { t7: 5 });
  const d = open({ plan: plan(row("t7", { pinned: true })), restore: plan(row("t7", { now: "t99", pinned: true })) });
  await settle();
  click(d.draw(), "cswap-restore-all");
  // Closed here: the dialog is not drawn again, and the list goes on.
  await d.list();
  assert.deepEqual(H.store.get("cswap.pins"), { t7: 5, t99: 5 });
  assert.deepEqual(H.toasts.map((n) => n.title), ["1 agent restored"]);
  assert.equal(d.calls.at(-1), "herdr restore --json --asleep");
  // A dialog opened later starts from the plan alone.
  const next = open({ plan: plan(row("t99", { did: "skipped", there: "running", why: "runs" })) });
  next.draw();
  await settle();
  assert.equal(H.store.has("cswap.restore.run"), false);
  assert.equal(texts(next.draw()).includes("restored"), false);
});

test("a moved agent stays in its place as restored until Check again", async () => {
  const answers = { plan: plan(row("t7")), restore: plan(row("t7", { now: "t99" })) };
  const d = open(answers);
  await settle();
  click(d.draw(), "one-t7");
  assert.equal(texts(d.draw()).includes("starting…"), true);
  assert.equal(byId(d.draw(), "cswap-restore-all").click, undefined, "a second restore while one is at work");
  answers.plan = plan(row("t99", { session: "s-t7", did: "skipped", there: "running", why: "runs" }));
  await d.list();
  d.draw();
  await settle();
  assert.equal(texts(d.draw()).includes("restored"), true);
  click(d.draw(), "cswap-restore-reload");
  await settle();
  // In the folded Running group now.
  assert.equal(texts(d.draw()).includes("restored"), false);
});

test("a failure goes away with Check again, and cswap's own words are shown", async () => {
  const answers = { plan: plan(row("t7")), restore: plan(row("t7", { did: "failed", why: "core reconnecting" })) };
  const d = open(answers);
  await settle();
  click(d.draw(), "one-t7");
  await d.list();
  d.draw();
  await settle();
  assert.equal(texts(d.draw()).includes("core reconnecting"), true);
  click(d.draw(), "cswap-restore-reload");
  await settle();
  assert.equal(texts(d.draw()).includes("core reconnecting"), false);
  assert.equal(texts(d.draw()).includes("to restore"), true);

  answers.restore = { code: 1, stdout: "", stderr: "Error: herdr is not running\n" };
  click(d.draw(), "cswap-restore-all");
  await d.list();
  assert.deepEqual(H.toasts.at(-1), { title: "Not restored", body: "herdr is not running", level: "error" });
  d.draw();
  await settle();
  assert.equal(typeof byId(d.draw(), "cswap-restore-all").click, "function", "the dialog stays locked");
});

test("two restores in the same millisecond are two restores", async (t) => {
  t.mock.method(Date, "now", () => 1_800_000_000_000);
  const d = open({ plan: plan(row("t7")), restore: plan(row("t7", { did: "failed", why: "no" })) });
  await settle();
  const ids = [];
  for (let i = 0; i < 3; i++) {
    click(d.draw(), "cswap-restore-all");
    ids.push(H.store.get(dialog.RESTORE).id);
    await d.list();
    d.draw();
    await settle();
    assert.equal(typeof byId(d.draw(), "cswap-restore-all").click, "function", `locked after restore ${i + 1}`);
  }
  assert.equal(new Set(ids).size, 3);
});

test("only the newest plan counts, and nothing is clicked while one is read", async () => {
  const waiting = [];
  const d = open({ plan: () => new Promise((r) => waiting.push(r)) });
  await settle();
  d.view.r.plan = JSON.parse(plan(row("t7")).stdout);
  for (const id of ["cswap-restore-all", "one-t7", "cswap-restore-asleep", "cswap-restore-previous", "cswap-restore-reload"]) {
    assert.equal(byId(d.draw(), id).click, undefined, id);
  }
  // Another look starts all the same: the first answer comes last.
  d.view.r.loading = false;
  click(d.draw(), "cswap-restore-previous");
  await settle();
  waiting[1](plan(row("t8")));
  await settle();
  waiting[0](plan(row("t1")));
  await settle();
  assert.deepEqual(d.view.r.plan.terminals.map((e) => e.terminal), ["t8"]);
});

test("every element has an id of its own", async () => {
  const d = open({ plan: plan(row("t7"), row("t8"), row("t7#saved", { did: "skipped", why: "occupied" })) });
  await settle();
  const ids = all(d.draw()).map((e) => e.key).filter(Boolean);
  assert.equal(ids.includes("state-t8") && ids.includes("time-t8"), true);
  assert.deepEqual(ids.filter((id, i) => ids.indexOf(id) !== i), []);
});

test("a request no list takes is dropped, and says so", async () => {
  const d = open({ plan: plan(row("t7")) });
  await settle();
  click(d.draw(), "cswap-restore-all");
  assert.equal(late.length, 1);
  late[0]();
  await settle();
  assert.deepEqual(H.toasts.map((n) => n.title), ["Nothing was restored"]);
  assert.equal(H.store.has(dialog.RESTORE) || H.store.has("cswap.restore.run"), false);
});

// A menu's request goes through the shared store to the list, which takes it
// by its id and clears it there.
test("a second request in the same millisecond is taken too", async (t) => {
  t.mock.method(Date, "now", () => 1_800_000_000_000);
  H.props = { agentAddress: "t7", overlay: 1 };
  const menu = new List();
  const list = new List();
  const took = [];
  list.sleepNow = (address) => took.push(`sleep ${address}`);
  list.wake = (address) => took.push(`wake ${address}`);
  const click = { stop_propagation() {} };
  for (const wake of [false, true, false]) {
    menu.requestSleep(wake, click);
    list.takeSleep(cx);
    await settle();
  }
  assert.deepEqual(took, ["sleep t7", "wake t7", "sleep t7"]);
});

// A save reply in which the agents at `terminals` wait, beside one that runs.
const saveOf = (...terminals) => ({
  saved_at: 1, agents: terminals.length + 1, waiting: terminals.length, sleep: POLICY,
  terminals: [{ terminal: "t1", agent: "claude", session: "s-t1" }, ...terminals.map((t) => ({ terminal: t, agent: "claude", session: `s-${t}`, waiting_since: 1 }))],
});
// The footer's restore after a stop, with cswap's answers in turn. Gives back
// what cswap was asked, or null when the footer started nothing.
async function afterStop(waiting, ...answers) {
  const footer = new Footer();
  footer.bin = "cswap";
  footer.saved = saveOf(...waiting);
  footer.checkSave = () => {};
  const calls = [];
  H.exec = async (_bin, args) => { calls.push(args.join(" ")); return answers.shift(); };
  const started = footer.restoreAsleep(cx);
  // The waits between the attempts are timers, which end at once here.
  for (let i = 0; i < 4; i++) await settle();
  return started ? calls : null;
}

test("a failed restore after a stop shows in the dialog, also over a newer save, until all are back", async () => {
  const down = { code: 1, stdout: "", stderr: "core reconnecting" };
  const asked = await afterStop(["t7", "t8"], plan(row("t7", { asleep: true, now: "t9" }), row("t8", { did: "failed" })), down, down);
  // Only those that wait: an agent closed since the last save stays closed.
  assert.deepEqual(asked, ["herdr restore t7 t8 --asleep --claim window --json", "herdr restore t8 --asleep --claim window --json", "herdr restore t8 --asleep --claim window --json"]);
  assert.equal(H.store.get("cswap.restore.error").message, "core reconnecting");
  assert.deepEqual(H.toasts.map((n) => n.title), ["1 agent back, the rest not restored"]);

  // The first attempt wrote a newer save than the one the footer read.
  const saved = (...terminals) => ok({ saved_at: 999, now: 1000, terminals });
  const back = row("t9", { did: "skipped", there: "asleep", can_wake: true });
  const answers = { plan: saved(back, row("t8")), restore: plan(row("t8", { now: "t10" })) };
  const d = open(answers);
  await settle();
  const banner = () => byId(d.draw(), "cswap-restore-startup");
  assert.match(texts(banner())[0], /failed just now: core reconnecting$/);
  click(d.draw(), "one-t8");
  answers.plan = saved(back, row("t10", { session: "s-t8", did: "skipped", there: "running" }));
  await d.list();
  d.draw();
  await settle();
  assert.equal(banner(), undefined);
  assert.equal(H.store.has("cswap.restore.error"), false);
});

test("the footer leaves the restore after a stop to cswap's login service", async () => {
  // The service claimed this start of herdr: cswap starts nothing for the window.
  const asked = await afterStop(["t7", "t8"], ok({ claimed_by: "service", ok: true, terminals: [] }));
  assert.deepEqual(asked, ["herdr restore t7 t8 --asleep --claim window --json"]);
  assert.deepEqual(H.toasts, [], "nothing to say: the service restores and logs");
  assert.equal(H.store.has("cswap.restore.error"), false);
  assert.equal(localStorage.getItem("restoreTries"), null, "no try counts");
  // The footer checks again later and gives way again; a reply naming the
  // window itself is an ordinary restore.
  const again = await afterStop(["t7"], ok({ claimed_by: "window", ok: true, terminals: [row("t7", { asleep: true, now: "t9" })] }));
  assert.deepEqual(again, ["herdr restore t7 --asleep --claim window --json"]);
  assert.deepEqual(H.toasts.map((n) => n.title), ["1 agent back, asleep"]);
});

test("a failed restore after a stop is tried again on later checks, then left with its line", async (t) => {
  let now = 1_800_000_000_000;
  t.mock.method(Date, "now", () => now);
  const no = () => plan(row("t8", { did: "failed", why: "ended" }));
  const back = row("t7", { asleep: true, now: "t9" });
  const line = () => H.store.get("cswap.restore.error")?.message;
  assert.equal((await afterStop(["t7", "t8"], plan(back, row("t8", { did: "failed" })), no(), no())).length, 3);
  // What is back is said at once, and what failed when it is given up on.
  assert.deepEqual(H.toasts.map((n) => n.title), ["1 agent back, asleep"]);
  assert.equal(line(), "1 agent did not come back");
  assert.equal(await afterStop(["t8"]), null, "not at the next check");

  now += 2 * 60000;
  const again = await afterStop(["t8"], no(), no(), no());
  assert.equal(again[0], "herdr restore t8 --asleep --claim window --json");
  assert.equal(H.toasts.length, 1);
  now += 2 * 60000;
  assert.equal(await afterStop(["t8"]), null, "later each time");
  now += 8 * 60000;
  await afterStop(["t8"], no(), no(), no());
  assert.deepEqual(H.toasts.map((n) => n.title), ["1 agent back, asleep", "1 agent did not come back"]);
  now += 1e10;
  assert.equal(await afterStop(["t8"]), null, "left to the dialog");
  assert.equal(line(), "1 agent did not come back");
});

test("a restore that works on a later try clears the line", async (t) => {
  let now = 1_800_000_000_000;
  t.mock.method(Date, "now", () => now);
  const down = { code: 1, stdout: "", stderr: "core reconnecting" };
  await afterStop(["t8"], down, down, down);
  assert.equal(H.store.get("cswap.restore.error").message, "core reconnecting");
  assert.deepEqual(H.toasts, []);
  now += 2 * 60000;
  await afterStop(["t8"], plan(row("t8", { now: "t10" })));
  assert.equal(H.store.has("cswap.restore.error"), false);
  assert.deepEqual(H.toasts.map((n) => n.title), ["1 agent back, awake"]);
});

test("Dismiss takes an agent that waits off the list, and only such a one has it", async () => {
  const runs = row("t9", { did: "skipped", there: "running" });
  const answers = { plan: plan(row("t7", { waiting: true }), row("t8"), runs), dismiss: ok({ dismissed: ["t7"] }) };
  const d = open(answers);
  await settle();
  assert.equal(byId(d.draw(), "dismiss-t8"), undefined);
  answers.plan = plan(row("t8"), runs);
  click(d.draw(), "dismiss-t7");
  assert.equal(byId(d.draw(), "cswap-restore-all").click, undefined, "a restore while it is taken off");
  await settle();
  assert.deepEqual(d.calls.slice(-3), ["herdr restore t7 --dismiss --json", "herdr sleep-policy --json", "herdr restore --dry-run --json --asleep"]);
  assert.equal(byId(d.draw(), "one-t7"), undefined);
  assert.deepEqual(H.toasts, []);

  answers.plan = plan(row("t8", { waiting: true }));
  answers.dismiss = { code: 1, stdout: "", stderr: "t8 does not wait for a restore" };
  click(d.draw(), "cswap-restore-reload");
  await settle();
  click(d.draw(), "dismiss-t8");
  await settle();
  assert.deepEqual(H.toasts.map((n) => n.body), ["t8 does not wait for a restore"]);
  assert.equal(typeof byId(d.draw(), "dismiss-t8").click, "function");
});

test("a save by hand brings cswap's sleep settings up to date too", async () => {
  H.store.set("cswap.sleep.policy", POLICY);
  const footer = new Footer();
  footer.bin = "cswap";
  H.exec = async () => ok({ saved_at: 1, agents: 1, sleep: OFF });
  footer.checkSave(cx, true);
  await settle();
  assert.deepEqual(H.store.get("cswap.sleep.policy"), OFF);
});

// The footer as it is drawn, with cswap's settings as the last save gave them.
const FASTGATE = { show: true, path: "/home/me/.local/bin/fastgate" };
function footer(fastgate, px = 157) {
  H.props = { footer: true };
  H.layout = { id: "root", children: [{ id: "sidebar", size: { px: 268 } }, { id: "sidebar-footer", size: { px } }] };
  if (fastgate !== undefined) H.store.set("cswap.sleep.policy", { ...POLICY, fastgate });
  const view = new Footer();
  view.bin = "cswap";
  return { view, draw: () => view.render(cx) };
}
// Its page as it was left, else once more on the first page.
const fastArgv = (bin) => ["sh", "-c", '"$0" tui --last-page || exec "$0" tui', bin];
const ROWS = ["settings", "cswap", "fastgate", "spaces", "machines"];
const rowsOf = (el) => all(el).map((e) => e.key).filter((id) => ROWS.includes(id));
const resizes = () => H.did.filter(([what]) => what === "layout.resize").map(([, args]) => args);

test("the footer counts the agents that wait, not every saved one", () => {
  const f = footer();
  const said = () => texts(byId(f.draw(), "cswap-saved-text"))[0];
  f.view.saved = saveOf("t7", "t8");
  assert.equal(said(), "herdr was stopped \u00b7 2 agents to restore");
  f.view.saved = { ...saveOf(), saved_at: Date.now() / 1000 };
  assert.equal(said(), "saved just now \u00b7 1 agent");
});

test("the footer has a fastgate row under cswap, when it is installed and shown", () => {
  assert.deepEqual(rowsOf(footer(FASTGATE).draw()), ROWS);
  const without = ROWS.filter((id) => id !== "fastgate");
  for (const said of [{ ...FASTGATE, show: false }, { show: true, path: null }, { show: false, path: null }, undefined]) {
    H.store.clear();
    assert.deepEqual(rowsOf(footer(said).draw()), without, JSON.stringify(said));
  }
  const icons = all(footer(FASTGATE).draw()).map((e) => e.src).filter((src) => typeof src === "string");
  assert.deepEqual(icons, ["mods/workspace-chrome/settings.svg", "mods/cswap-chrome/cswap.svg", "mods/cswap-chrome/fastgate.svg", "mods/workspace-chrome/layers.svg", "mods/workspace-chrome/server.svg"]);
});

test("the footer is as high as its rows, and a height of a person's own stays", async () => {
  const f = footer(FASTGATE);
  f.draw();
  f.draw();
  await settle();
  assert.deepEqual(resizes(), [{ id: "sidebar-footer", px: 185 }]);
  // Turned off in cswap: back to the height without it.
  H.did.length = 0;
  footer({ ...FASTGATE, show: false }, 185).draw();
  await settle();
  assert.deepEqual(resizes(), [{ id: "sidebar-footer", px: 157 }]);
  H.did.length = 0;
  for (const [said, px] of [[FASTGATE, 185], [undefined, 157], [FASTGATE, 220]]) {
    H.store.clear();
    footer(said, px).draw();
  }
  await settle();
  assert.deepEqual(resizes(), []);
});

test("a click opens fastgate tui in its own terminal, and the cswap row its dashboard", async () => {
  const f = footer(FASTGATE);
  H.hc = async () => ok({ address: "t50" });
  const opened = () => H.did.filter(([what]) => what === "open").map(([, spec]) => spec.layout);
  click(f.draw(), "fastgate");
  await settle();
  const [, ...hc] = H.did.find(([what]) => what === "hc");
  assert.deepEqual(hc, ["run", "--bg", "--json", "--no-parent", "--no-notify", "--rm", "--name", "fastgate-dashboard", "--label", "cswap.utility=1", "--cwd", "/home/me", "--", ...fastArgv(FASTGATE.path)]);
  assert.deepEqual(opened()[0].children.map((c) => c.content), [{ mod: "cswap-chrome", props: { dashboard: "t50", of: "fastgate" } }, { terminal: "t50" }]);

  // A key asks for cswap's while that one is open: it takes its place.
  H.did.length = 0;
  click(f.draw(), "cswap");
  await settle();
  assert.deepEqual(H.did.map(([what]) => what), ["hc", "close", "open"]);
  assert.deepEqual(H.did[0].slice(-3), ["--", "cswap", "--last-page"]);

  // Still running: shown again, not started twice.
  H.did.length = 0;
  H.terminals = [{ address: "t50", name: "fastgate-dashboard", state: "live" }];
  click(f.draw(), "fastgate");
  await settle();
  assert.deepEqual(H.did.map(([what]) => what), ["close", "open"]);
  assert.deepEqual(H.toasts, []);
});

test("the bar names its program; closing ends its terminal", () => {
  const bar = (props) => { H.props = { overlay: 7, ...props }; return new Footer().render(cx); };
  assert.deepEqual(texts(bar({ dashboard: "t50", of: "fastgate" })).slice(0, 2), ["fastgate", "tests and checks"]);
  assert.deepEqual(texts(bar({ dashboard: "t9", of: "cswap" })).slice(0, 2), ["cswap", "accounts and usage"]);
  assert.equal(texts(bar({ dashboard: "t9" }))[0], "cswap", "a bar from before fastgate's");
  click(bar({ dashboard: "t9", of: "cswap" }), "cswap-dashboard-close");
  assert.deepEqual(H.did, [["terminal.kill", { terminal: "t9" }], ["close", 7]]);
  H.did.length = 0;
  click(bar({ dashboard: "t50", of: "fastgate" }), "cswap-dashboard-close");
  assert.deepEqual(H.did, [["terminal.kill", { terminal: "t50" }], ["close", 7]]);
});

test("fastgate starts once more without --last-page when that fails, and only then", { skip: process.platform === "win32" }, () => {
  const dir = mkdtempSync(join(tmpdir(), "fast gate-"));
  try {
    const bin = join(dir, "fastgate"), log = join(dir, "log");
    // What `sh` runs for a fastgate that ends each start with these codes.
    const starts = (withPage, plain) => {
      writeFileSync(log, "");
      writeFileSync(bin, `#!/bin/sh\necho "$*" >> "$(dirname "$0")/log"\n[ "$2" = --last-page ] && exit ${withPage}\nexit ${plain}\n`, { mode: 0o755 });
      const [cmd, ...args] = DASHBOARDS.fastgate.argv(bin);
      const { status } = spawnSync(cmd, args);
      return [status, readFileSync(log, "utf8").trim().split("\n")];
    };
    assert.deepEqual(starts(0, 0), [0, ["tui --last-page"]], "left with q");
    assert.deepEqual(starts(2, 0), [0, ["tui --last-page", "tui"]], "an older fastgate");
    assert.deepEqual(starts(2, 1), [1, ["tui --last-page", "tui"]], "never a third time");
  } finally { rmSync(dir, { recursive: true }); }
});

test("a key that asks for fastgate where it is not installed says so", async () => {
  const f = footer({ show: true, path: null });
  f.view.openDashboard(cx, "fastgate");
  await settle();
  assert.deepEqual(H.toasts, [{ title: "Could not open fastgate", body: "fastgate is not installed", level: "error" }]);
  assert.equal(f.view.busy().has("dashboard:"), false);
});

// ---- the shown space's machine ------------------------------------------------

const VPS = [{ id: "s1", active: false, machine: null, tabs: [] }, { id: "vps/s2", active: true, machine: "vps", tabs: [] }];
// cswap on "vps": found by the shell lookup there, and its sleep-policy.
function onVps(policy, calls = []) {
  H.exec = async (bin, args, opts) => {
    calls.push([opts?.on ?? "here", bin === "sh" ? "find" : args.join(" ")]);
    if (opts?.on !== "vps") return { code: 0, stdout: "cswap 1", stderr: "" };
    if (bin === "sh") return { code: 0, stdout: "/srv/far/.local/bin/cswap\n", stderr: "" };
    return ok(policy);
  };
  return calls;
}

test("on another machine, the cswap row opens that machine's dashboard there", async () => {
  H.spaces = VPS;
  const calls = onVps({ ...POLICY });
  const f = footer(FASTGATE);
  H.hc = async () => ok({ address: "vps/t9" });
  // A dashboard of the same name runs here: it is this computer's, not vps's.
  H.terminals = [{ address: "t50", name: "cswap-dashboard", state: "live" }];
  click(f.draw(), "cswap");
  await settle();
  const [, ...hc] = H.did.find(([what]) => what === "hc");
  assert.deepEqual(hc, ["run", "--on", "vps", "--bg", "--json", "--no-parent", "--no-notify", "--rm", "--name", "cswap-dashboard", "--label", "cswap.utility=1", "--", "/srv/far/.local/bin/cswap", "--last-page"]);
  assert.ok(calls.some(([on, what]) => on === "vps" && what === "find"));
  const layout = H.did.find(([what]) => what === "open")[1].layout;
  assert.deepEqual(layout.children.map((c) => c.content), [{ mod: "cswap-chrome", props: { dashboard: "vps/t9", of: "cswap", machine: "vps" } }, { terminal: "vps/t9" }]);
  // Its bar says where it runs; its ✕ ends it there.
  H.props = { overlay: 7, dashboard: "vps/t9", of: "cswap", machine: "vps" };
  const bar = new Footer().render(cx);
  assert.deepEqual(texts(bar).slice(0, 2), ["cswap", "accounts and usage on vps"]);
  H.did.length = 0;
  click(bar, "cswap-dashboard-close");
  assert.deepEqual(H.did, [["terminal.kill", { terminal: "vps/t9" }], ["close", 7]]);

  // Still running on vps: shown again as it was left, not started twice.
  H.did.length = 0;
  H.terminals = [{ address: "t50", name: "cswap-dashboard", state: "live" }, { address: "vps/t9", name: "cswap-dashboard", state: "live" }];
  footer(FASTGATE).view.openDashboard(cx, "cswap");
  await settle();
  assert.deepEqual(H.did.map(([what]) => what), ["open"]);
  assert.equal(H.did[0][1].layout.children[1].content.terminal, "vps/t9");
});

test("fastgate's row follows the shown machine's cswap, not this computer's", async () => {
  // Installed here, and here's row shows.
  assert.ok(rowsOf(footer(FASTGATE).draw()).includes("fastgate"));
  // On vps, nothing is known yet: no row, and vps's cswap is asked.
  H.spaces = VPS;
  const calls = onVps({ ...POLICY, fastgate: { show: true, path: null } });
  const f = footer(FASTGATE);
  assert.ok(!rowsOf(f.draw()).includes("fastgate"));
  await settle();
  assert.deepEqual(calls.filter(([on]) => on === "vps").map(([, what]) => what), ["find", "herdr sleep-policy --json"]);
  // Not installed there: still no row, and a key that asks for it says where.
  assert.ok(!rowsOf(f.draw()).includes("fastgate"));
  f.view.openDashboard(cx, "fastgate");
  await settle();
  assert.deepEqual(H.toasts.map((n) => n.body), ["fastgate is not installed on vps"]);
  // Installed there: the row shows, and opens vps's fastgate.
  onVps({ ...POLICY, fastgate: { show: true, path: "/srv/far/.local/bin/fastgate" } });
  f.view.readPolicy(cx, "vps");
  await settle();
  assert.ok(rowsOf(f.draw()).includes("fastgate"));
  H.hc = async () => ok({ address: "vps/t4" });
  H.did.length = 0;
  click(f.draw(), "fastgate");
  await settle();
  const [, ...hc] = H.did.find(([what]) => what === "hc");
  assert.deepEqual(hc.slice(0, 3), ["run", "--on", "vps"]);
  assert.deepEqual(hc.slice(-5), ["--", ...fastArgv("/srv/far/.local/bin/fastgate")]);
  // Back on this computer: its own row, from its own cswap.
  H.spaces = undefined;
  assert.ok(rowsOf(f.draw()).includes("fastgate"));
});

test("a machine that cannot be reached: the dashboard says why, and nothing hangs", async () => {
  H.spaces = VPS;
  H.machines = [{ name: null, layout: "ready" }, { name: "vps", layout: "unavailable" }];
  H.exec = async () => { throw new Error("machine unreachable"); };
  const f = footer(FASTGATE);
  f.draw();
  f.view.openDashboard(cx, "cswap");
  await settle();
  assert.deepEqual(H.toasts, [{ title: "Could not open cswap", body: "vps is off or out of reach", level: "error" }]);
  assert.equal(f.view.busy().has("dashboard:vps"), false);
  assert.ok(!rowsOf(f.draw()).includes("fastgate"));
});

// ---- a stalled or switched machine never gets in the way ----------------------

const HERE_ONLY = [{ id: "s1", active: true, machine: null, tabs: [] }, { id: "vps/s2", active: false, machine: "vps", tabs: [] }];
// A footer on vps whose cswap was found there before (`Cswaps.bins`).
function cachedOnVps() {
  H.spaces = VPS;
  H.exec = async () => { throw new Error("exec should not be needed"); };
  const f = footer();
  f.view.cswaps().bins.set("vps", "/srv/far/.local/bin/cswap");
  return f;
}
const release = () => { for (const r of late.splice(0)) r(); };

test("hc's errors are one plain line, never its JSON", () => {
  const json = JSON.stringify({ error: { hint: "hc machine login vps", kind: "machine_unreachable", message: "vps: ssh: connect to host vps port 22: Connection timed out" } });
  assert.equal(hcError(json, "vps"), "vps: ssh: connect to host vps port 22: Connection timed out");
  assert.equal(hcError(JSON.stringify({ error: { kind: "machine_unknown" } }), "vps"), "machine unknown");
  assert.equal(hcError(JSON.stringify({ error: {} }), "vps"), null);
  assert.equal(hcError("warning: x\nError: no such program\n"), "no such program");
  assert.equal(hcError(json, "vps", (m) => m === "vps"), "vps is off or out of reach");
  assert.equal(addressOf(JSON.stringify({ address: "t9" }), "vps"), "vps/t9");
  assert.equal(addressOf(JSON.stringify({ address: "vps/t9" }), "vps"), "vps/t9");
  assert.equal(addressOf(JSON.stringify({ address: "t9" })), "t9");
  for (const bad of ["{}", "null", "not json", JSON.stringify({ address: "" }), JSON.stringify({ address: 7 })]) assert.equal(addressOf(bad, "vps"), null, bad);
});

test("a failed hc run on another machine says why in one line", async () => {
  const f = cachedOnVps();
  H.hc = async () => ({ code: 4, stdout: "", stderr: JSON.stringify({ error: { kind: "machine_unreachable", message: "vps: connection refused", hint: "check it" } }) });
  f.view.openDashboard(cx, "cswap");
  await settle();
  assert.deepEqual(H.toasts, [{ title: "Could not open cswap", body: "vps: connection refused", level: "error" }]);
  assert.equal(f.view.busy().has("dashboard:vps"), false);
});

test("an hc run that answers with no address opens nothing", async () => {
  const f = cachedOnVps();
  H.hc = async () => ok({});
  f.view.openDashboard(cx, "cswap");
  await settle();
  assert.deepEqual(H.toasts.map((n) => n.body), ["could not start cswap"]);
  assert.ok(!H.did.some(([what]) => what === "open"));
});

test("a stalled hc run on another machine ends in time, and never blocks this computer's dashboards", async () => {
  const f = cachedOnVps();
  let answer;
  H.hc = (args) => (args.includes("--on") ? new Promise((r) => { answer = r; }) : Promise.resolve(ok({ address: "t50" })));
  f.view.openDashboard(cx, "cswap");
  await settle();
  assert.equal(f.view.busy().has("dashboard:vps"), true);
  // Meanwhile, on this computer: its dashboard opens.
  H.spaces = HERE_ONLY;
  f.view.bin = "cswap";
  f.view.openDashboard(cx, "cswap");
  await settle();
  assert.equal(H.did.filter(([what]) => what === "open").length, 1);
  assert.equal(H.did.find(([what]) => what === "open")[1].layout.children[1].content.terminal, "t50");
  // vps runs out its time: one plain line, and its lock is free.
  release();
  await settle();
  assert.deepEqual(H.toasts.map((n) => n.body), ["no answer from vps in 20 s"]);
  assert.equal(f.view.busy().has("dashboard:vps"), false);
  // It answers after all: what it started is ended, not left running.
  H.did.length = 0;
  answer(ok({ address: "t9" }));
  await settle();
  assert.deepEqual(H.did, [["terminal.kill", { terminal: "vps/t9" }]]);
});

test("a switch while a dashboard opens: nothing opens over the new space, and what it started is ended", async () => {
  // Switched while cswap was looked for on vps: nothing is started.
  H.spaces = VPS;
  let found;
  H.exec = (bin) => (bin === "sh" ? new Promise((r) => { found = r; }) : Promise.resolve(ok({})));
  let f = footer();
  H.hc = async () => ok({ address: "t9" });
  f.view.openDashboard(cx, "cswap");
  await settle();
  H.spaces = HERE_ONLY;
  found({ code: 0, stdout: "/srv/far/.local/bin/cswap\n", stderr: "" });
  await settle();
  assert.deepEqual(H.did.map(([what]) => what), []);
  assert.deepEqual(H.toasts, []);
  // Switched while hc started it: it is ended, and no dialog opens.
  f = cachedOnVps();
  let started;
  H.hc = () => new Promise((r) => { started = r; });
  f.view.openDashboard(cx, "cswap");
  await settle();
  H.spaces = HERE_ONLY;
  started(ok({ address: "t9" }));
  await settle();
  assert.deepEqual(H.did.filter(([what]) => what !== "hc"), [["terminal.kill", { terminal: "vps/t9" }]]);
  assert.deepEqual(H.toasts, []);
});

test("a key for fastgate before vps's settings were read waits for them", async () => {
  H.spaces = VPS;
  const calls = onVps({ ...POLICY, fastgate: { show: true, path: "/srv/far/.local/bin/fastgate" } });
  const f = footer(FASTGATE);
  H.hc = async () => ok({ address: "vps/t4" });
  f.view.openDashboard(cx, "fastgate");
  await settle();
  assert.deepEqual(H.toasts, []);
  const [, ...hc] = H.did.find(([what]) => what === "hc");
  assert.deepEqual(hc.slice(-5), ["--", ...fastArgv("/srv/far/.local/bin/fastgate")]);
  // One read of vps's settings, shared with the row's own.
  f.draw();
  await settle();
  assert.equal(calls.filter(([, what]) => what === "herdr sleep-policy --json").length, 1);
  // Never read, and vps cannot be reached: it says that, not "not installed".
  H.toasts.length = 0;
  H.exec = async () => { throw new Error("connection refused"); };
  const g = footer(FASTGATE);
  g.view.openDashboard(cx, "fastgate");
  await settle();
  assert.deepEqual(H.toasts.map((n) => n.body), ["vps cannot be reached: connection refused"]);
});

test("quick switches back to a machine do not ask its settings again", async () => {
  H.spaces = VPS;
  const calls = onVps({ ...POLICY });
  const f = footer();
  for (const sp of [VPS, HERE_ONLY, VPS, HERE_ONLY, VPS]) {
    H.spaces = sp;
    f.draw();
    await settle();
  }
  assert.equal(calls.filter(([, what]) => what === "herdr sleep-policy --json").length, 1);
  // Later than FRESH_MS: asked again.
  f.view.policyAt.set("vps", Date.now() - 16000);
  H.spaces = HERE_ONLY; f.draw();
  H.spaces = VPS; f.draw();
  await settle();
  assert.equal(calls.filter(([, what]) => what === "herdr sleep-policy --json").length, 2);
});

// ---- a machine's icon --------------------------------------------------------

const icons = await import("../mods/cswap-agents/machine-icons.js");
const { machinesMenu } = await import("../mods/cswap-agents/machines.js");
const pictures = (el) => all(el).map((e) => e.src).filter((src) => typeof src === "string");
const iconsIn = (el) => pictures(el).filter((src) => src.includes("/icons/"));

test("a machine nobody picked an icon for has one by its name, and it stays the same", () => {
  assert.equal(icons.choiceOf({}, null), null, "this computer has none");
  const box = icons.choiceOf({}, "box");
  assert.deepEqual(icons.choiceOf(undefined, "box"), box);
  const some = ["box", "vps", "nas", "devbox", "studio", "attic", "pi", "gpu-1"].map((n) => icons.choiceOf({}, n));
  assert.ok(new Set(some.map((c) => c.icon)).size >= 5, "machines get different ones");
  for (const c of some) {
    // Not a brand or a kind of machine: it would claim something.
    assert.ok(icons.ICONS.indexOf(c.icon) >= icons.ICONS.indexOf("rocket"), c.icon);
    assert.ok(icons.COLORS[c.color], c.color);
  }
  // An icon a newer version saved, and a color: its own instead.
  assert.deepEqual(icons.choiceOf({ box: { icon: "from-later", color: "red" } }, "box"), box);
  assert.deepEqual(icons.choiceOf({ box: { icon: "nas", color: "from-later" } }, "box"), { icon: "nas", color: box.color });
});

test("the icons are ten in a row, each one once and with its file", () => {
  assert.equal(new Set(icons.ICONS).size, icons.ICONS.length);
  assert.equal(icons.ICONS.length % icons.PER_ROW, 0);
  for (const n of icons.ICONS) {
    const svg = readFileSync(new URL(`../${icons.iconPath(n)}`, import.meta.url), "utf8");
    assert.ok(svg.startsWith("<svg ") && svg.includes("currentColor"), n);
  }
});

test("a brand has its original color first; other icons have the ten colors", () => {
  const t = { foreground: "#ffffff" };
  const brands = icons.ICONS.filter((n) => icons.colorsOf(n)[0] === "original");
  assert.deepEqual(brands.slice(0, 6), ["apple", "nvidia", "asus", "aws", "azure", "google-cloud"]);
  assert.equal(brands.length, 16);
  assert.equal(icons.colorOf(t, "original", "nvidia"), "#76b900");
  assert.equal(icons.colorsOf("nvidia").length, 11);
  // A black logo is drawn in the text's color, so there is no second one of it.
  assert.equal(icons.colorOf(t, "original", "apple"), "#ffffff");
  assert.ok(!icons.colorsOf("apple").includes("default"));
  assert.deepEqual(icons.colorsOf("rocket"), Object.keys(icons.COLORS));
  // Kept and read back; an icon with no original color gets one that it has.
  assert.deepEqual(icons.choiceOf({ box: { icon: "aws", color: "original" } }, "box"), { icon: "aws", color: "original" });
  assert.notEqual(icons.choiceOf({ box: { icon: "rocket", color: "original" } }, "box").color, "original");
});

test("the Machines panel: a click on the icon opens the icons, then the colors, and a color ends it", () => {
  const view = { mData: { machines: [{ name: "vps", state: "connected", can_off: true }] }, mBusy: {}, mNote: {}, mEdit: null, mPick: null, menuHandle: { focus() {} } };
  const kept = () => H.store.get(icons.MACHINE_ICONS)?.vps;
  const press = (id) => byId(machinesMenu(view, theme), id).click({}, { ...cx, stop_propagation() {} });
  const first = icons.choiceOf({}, "vps");
  assert.deepEqual(iconsIn(machinesMenu(view, theme)), [icons.iconPath(first.icon)]);
  press("machines-icon-vps");
  assert.equal(iconsIn(machinesMenu(view, theme)).length, icons.ICONS.length);
  assert.equal(byId(machinesMenu(view, theme), "machine-color-orange"), undefined, "no colors before an icon");
  press("machine-icon-aws");
  assert.deepEqual(iconsIn(machinesMenu(view, theme)), icons.colorsOf("aws").map(() => icons.iconPath("aws")));
  assert.equal(kept(), undefined, "nothing kept before the color");
  press("machine-color-orange");
  assert.deepEqual(kept(), { icon: "aws", color: "orange" });
  // The list is back by itself.
  assert.ok(byId(machinesMenu(view, theme), "machines-icon-vps"));
  assert.deepEqual(iconsIn(machinesMenu(view, theme)), [icons.iconPath("aws")]);
  // None is a choice too: it does not fall back to the one by its name.
  press("machines-icon-vps");
  press("machine-icon-none");
  assert.equal(icons.choiceOf(H.store.get(icons.MACHINE_ICONS), "vps"), null);
  assert.ok(byId(machinesMenu(view, theme), "machines-icon-vps"));
  assert.deepEqual(iconsIn(machinesMenu(view, theme)), []);
});

test("a row leads with the agent's icon, then its machine's; a row of this computer has the agent's alone", () => {
  const list = Object.assign(Object.create(List.prototype), { machineIcons: { vps: { icon: "nas", color: "blue" }, bare: { icon: null, color: null } }, leadId: 0 });
  const pic = Object.assign(H.element(), { src: "icons/codex.svg" });
  assert.deepEqual(pictures(list.leadIcons(theme, pic, "vps", true)), ["icons/codex.svg", icons.iconPath("nas")]);
  assert.deepEqual(pictures(list.leadIcons(theme, pic, null, true)), ["icons/codex.svg"]);
  assert.deepEqual(pictures(list.leadIcons(theme, pic, "bare")), ["icons/codex.svg"]);
  assert.equal(list.leadIcons(theme, null, null), null);
});
