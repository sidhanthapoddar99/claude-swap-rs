// The bottom bar's view at work, with stand-ins for herdr and its elements:
// what it keeps from cswap's answers, and which popover a draw opens.
import { test } from "node:test";
import assert from "node:assert/strict";
import { registerHooks } from "node:module";

// An element keeps its id, its texts and children, and a popover's state.
class Element {
  constructor() { this.kids = []; }
  id(v) { this.key = v; return this; }
  child(x) { this.kids.push(x); return this; }
  children(xs) { this.kids.push(...xs); return this; }
  when(on, f) { return on ? f(this) : this; }
  open(v) { this.isOpen = v; return this; }
  trigger(x) { this.kids.push(x); return this; }
  content(x) { this.kids.push(x); return this; }
  on_size_change(f) { this.sized = f; return this; }
  on_open_change(f) { this.opened = f; return this; }
  on_click(f) { this.clicked = f; return this; }
  tooltip(v) { this.tip = v; return this; }
  spin(ms) { this.spinning = ms; return this; }
}
const element = () => {
  const el = new Proxy(new Element(), { get: (o, k) => (k in o || typeof k === "symbol" ? o[k] : k === "then" ? undefined : () => el) });
  return el;
};
const path = () => new Proxy({}, { get: (_o, k) => (k === "build" ? () => ({}) : k === "then" ? undefined : () => path()) });
const H = (globalThis.statusStandIn = { element, path, exec: null, View: class {}, store: new Map() });
globalThis.window = { paint_path: () => element(), viewport_size: () => ({ height: 900 }) };
const exportsOf = (all) => `const H = globalThis.statusStandIn;\n${Object.entries(all).map(([k, v]) => `export const ${k} = ${v};`).join("\n")}`;
const el = "() => H.element()";
const sources = {
  herdr: exportsOf({
    spaces: "() => []", agents: "() => []", keys: "() => []", run: "() => null", window: "() => ({ visible: true })",
    theme: "() => new Proxy({}, { get: () => '#101010' })", exec: "(...a) => H.exec(...a)", home: "() => '/home/me'",
    checking: "() => false", shared: "(k) => H.store.get(k)", setShared: "(k, v) => { H.store.set(k, v); return null; }", nextCommand: "() => (H.commands?.length ? Promise.resolve(H.commands.shift()) : new Promise((r) => { H.wake = r; }))",
  }),
  "gpui-kit": exportsOf({ div: el, svg: el, View: "H.View", PathBuilder: "{ stroke: () => H.path(), fill: () => H.path() }" }),
  "gpui-base": exportsOf({ h_flex: el, v_flex: el, Popover: "{ new: (id) => H.element().id(id) }" }),
};
registerHooks({
  resolve: (name, ctx, next) => (name in sources ? { url: `standin:${name}`, shortCircuit: true } : next(name, ctx)),
  load: (url, ctx, next) => (url.startsWith("standin:") ? { format: "module", source: sources[url.slice(8)], shortCircuit: true } : next(url, ctx)),
});
const { default: Status } = await import("../mods/cswap-status/main.js");

const cx = { spawn: (f) => { f(cx); }, notify() {}, timer: { every: () => ({ cancel() {} }) } };
const settle = async () => { for (let i = 0; i < 8; i++) await new Promise(setImmediate); };
const NOW = Date.now();
const iso = (ms) => new Date(ms).toISOString();
const account = (key, over = {}) => ({
  key, agent: "codex", agent_name: "Codex", color: "#10a37f", name: key, enabled: true, signed_in: true, hidden_in: [],
  state: "ready", fetched_at: iso(NOW - 60000), windows: [{ kind: "weekly", label: "week", used_pct: 40, resets_at: iso(NOW + 3 * 86400000) }], ...over,
});

// Every element under `node`, depth first.
function* all(node) {
  if (!node || typeof node !== "object") return;
  yield node;
  for (const k of node.kids ?? []) yield* all(k);
}
const texts = (node) => [...all(node)].flatMap((n) => n.kids.filter((k) => typeof k === "string"));
const popovers = (node) => [...all(node)].filter((n) => typeof n.key === "string" && n.key.startsWith("cswap-usage-") && "isOpen" in n);

// A bar whose cswap answers `answers` in turn.
async function bar(...answers) {
  H.exec = async (_bin, args) => (args[0] === "--version" ? { code: 0, stdout: "cswap 1", stderr: "" } : answers.shift());
  const view = new Status();
  view.init({}, cx);
  await settle();
  return view;
}
const ok = (v) => ({ code: 0, stdout: JSON.stringify(v), stderr: "" });

test("an answer that is not a list of accounts keeps the last good one", async () => {
  const view = await bar(ok([account("a")]), ok(null), ok({ error: "x" }), { code: 0, stdout: "not json", stderr: "" });
  assert.deepEqual(view.list.map((a) => a.key), ["a"]);
  for (let i = 0; i < 3; i++) { view.read(cx); await settle(); }
  assert.deepEqual(view.list.map((a) => a.key), ["a"]);
});

test("malformed accounts draw without throwing", async () => {
  const view = await bar(ok([account("a", { hidden_in: {} }), account(undefined), account("c", { name: undefined, windows: null })]));
  view.room = 500;
  const drawn = view.render();
  assert.deepEqual(popovers(drawn).map((p) => p.key), ["cswap-usage-a", "cswap-usage-c"]);
});

test("an open popup moves when its ring goes away, and closes when none is left", async () => {
  const view = await bar(ok([account("a"), account("b"), account("c")]));
  view.room = 500;
  view.open = "c";
  let drawn = view.render();
  assert.deepEqual(popovers(drawn).filter((p) => p.isOpen).map((p) => p.key), ["cswap-usage-c"]);
  // A narrow bar puts c into +N: the popup hangs on +N, in this same draw.
  view.room = 50; // one ring and +2
  drawn = view.render();
  assert.equal(view.open, "more");
  assert.deepEqual(popovers(drawn).filter((p) => p.isOpen).map((p) => p.key), ["cswap-usage-more"]);
  // Wide again: +N is gone, so the first ring.
  view.room = 500;
  drawn = view.render();
  assert.equal(view.open, "a");
  assert.deepEqual(popovers(drawn).filter((p) => p.isOpen).map((p) => p.key), ["cswap-usage-a"]);
  // cswap no longer lists a: the first ring left.
  view.list = [account("b")];
  view.render();
  assert.equal(view.open, "b");
  // No ring at all: closed, so it never opens by itself later.
  view.list = [];
  view.render();
  assert.equal(view.open, null);
  view.list = [account("b")];
  assert.deepEqual(popovers(view.render()).filter((p) => p.isOpen), []);
});

test("the popup says why an account is old when only a later line is", async () => {
  const stale = account("a", {
    fetched_at: iso(NOW - 5 * 3600000),
    windows: [
      { kind: "weekly", label: "week", used_pct: 0, resets_at: iso(NOW - 3600000) },
      { kind: "session", label: "5h", used_pct: 40, resets_at: iso(NOW + 2 * 3600000) },
    ],
  });
  const view = await bar(ok([stale]));
  view.room = 500;
  view.open = "a";
  assert.ok(texts(view.render()).includes("read 5 h ago"));
});

// ---- the refresh button -----------------------------------------------------

// A bar whose cswap answers through `answer(args)`, with every call kept and
// the timers it set, so a test can fire them.
async function scripted(answer) {
  const calls = [];
  H.exec = async (_bin, args) => {
    calls.push(args.join(" "));
    return args[0] === "--version" ? { code: 0, stdout: "cswap 1", stderr: "" } : answer(args);
  };
  const timers = [];
  const tcx = { spawn: (f) => { Promise.resolve(f(tcx)).catch(() => {}); }, notify() {}, timer: { every: (_ms, f) => { timers.push(f); return { cancel() {} }; } } };
  const view = new Status();
  view.init({}, tcx);
  await settle();
  view.room = 500;
  return { view, calls, timers, cx: tcx };
}
const find = (node, key) => [...all(node)].find((n) => n.key === key);
const openPopup = (view, key = "a") => { view.open = key; return view.render(); };
const refreshes = (calls) => calls.filter((c) => c === "refresh").length;

test("the header says when cswap last fetched, as the dashboard does", async () => {
  const { view } = await scripted(() => ok([account("a", { fetched_at: iso(Date.now() - 3 * 60000) }), account("b", { fetched_at: iso(Date.now() - 9 * 60000) })]));
  const drawn = openPopup(view);
  assert.ok(texts(drawn).includes("3m ago"));
  assert.ok(!texts(drawn).includes("from cswap's last refresh"));
  assert.equal(find(drawn, "cswap-usage-refresh").tip, "Refresh usage");
});

test("nothing but a click refreshes: not opening, the minute's read, the palette or a hover", async () => {
  // The palette's "Usage of each account" opens the popup, then closes it.
  H.commands = ["usage", "usage"];
  const { view, calls, timers, cx } = await scripted(() => ok([account("a")]));
  assert.equal(H.commands.length, 0);
  const drawn = openPopup(view);
  find(drawn, "cswap-usage-a").opened(true, cx);
  await settle();
  for (const tick of timers) { tick(cx); await settle(); }
  view.render();
  assert.equal(refreshes(calls), 0);
  assert.ok(calls.filter((c) => c === "list --json").length >= 3);
});

test("one refresh at a time: more clicks while it runs do nothing", async () => {
  let finish;
  const { view, calls, cx } = await scripted((args) => (args[0] === "refresh"
    ? new Promise((done) => { finish = done; })
    : ok([account("a", { fetched_at: iso(Date.now()) })])));
  let drawn = openPopup(view);
  find(drawn, "cswap-usage-refresh").clicked({}, cx);
  await settle();
  // Busy: a spinner, no click, and the popup stays open on the old numbers.
  drawn = openPopup(view);
  const button = find(drawn, "cswap-usage-refresh");
  assert.ok(!("clicked" in button), "no click while busy");
  assert.equal(button.tip, "Refreshing usage\u2026");
  assert.ok([...all(button)].some((n) => n.spinning));
  view.refresh(cx);
  view.refresh(cx);
  await settle();
  assert.equal(refreshes(calls), 1);
  assert.equal(view.open, "a");
  // Done: the list is read again, and the button is back.
  const before = calls.length;
  finish({ code: 0, stdout: "", stderr: "" });
  await settle();
  assert.deepEqual(calls.slice(before), ["list --json"]);
  assert.equal(view.refreshing, false);
  assert.equal(view.note, null);
  drawn = openPopup(view);
  assert.ok("clicked" in find(drawn, "cswap-usage-refresh"));
  assert.ok(texts(drawn).includes("just now"));
});

test("a failed refresh keeps the numbers and says so", async () => {
  const old = [account("a", { fetched_at: iso(Date.now() - 2 * 3600000) })];
  let refresh = () => ({ code: 1, stdout: "", stderr: "Error: the registry is locked\n" });
  let list = () => ok(old);
  const { view, cx } = await scripted((args) => (args[0] === "refresh" ? refresh() : list()));
  view.refresh(cx);
  await settle();
  let drawn = openPopup(view);
  assert.deepEqual(view.list.map((a) => a.windows[0].used_pct), [40]);
  assert.ok(texts(drawn).includes("Not refreshed: the registry is locked; showing the last numbers"));
  assert.ok(texts(drawn).includes("2h ago"), "the time stays the last fetch's");
  // cswap's refresh ran, but this account's vendor failed: cswap keeps its last numbers.
  refresh = () => ok("");
  list = () => ok([{ ...old[0], error: "the vendor did not answer", state: "stale" }]);
  view.refresh(cx);
  await settle();
  drawn = openPopup(view);
  assert.ok(texts(drawn).includes("Not refreshed: the vendor did not answer; showing the last numbers"));
  assert.deepEqual(view.list.map((a) => a.windows[0].used_pct), [40]);
  // No answer at all, and cswap cannot be read after: the last list stays.
  refresh = () => Promise.reject(new Error("timed out"));
  list = () => Promise.reject(new Error("timed out"));
  view.refresh(cx);
  await settle();
  assert.equal(view.list[0].key, "a");
  assert.match(view.note.text, /^Not refreshed: timed out; showing the last numbers$/);
  assert.equal(view.refreshing, false);
});

test("the palette's Refresh usage opens the popup and refreshes once", async () => {
  const { view, calls } = await scripted(() => ok([account("a", { fetched_at: iso(Date.now()) })]));
  view.render();
  assert.equal(view.open, null);
  H.wake("refresh");
  await settle();
  assert.equal(view.open, "a");
  assert.equal(refreshes(calls), 1);
  assert.equal(view.note, null);
});

test("a read begun before a refresh ended does not undo its numbers", async () => {
  let slow;
  let n = 0;
  const { view, cx } = await scripted((args) => {
    if (args[0] === "refresh") return ok("");
    n += 1;
    // The minute's read hangs; the refresh's own read is quick.
    if (n === 2) return new Promise((done) => { slow = done; });
    return ok([account("a", { windows: [{ kind: "weekly", label: "week", used_pct: n === 1 ? 40 : 70 }] })]);
  });
  view.read(cx);
  view.refresh(cx);
  await settle();
  assert.equal(view.list[0].windows[0].used_pct, 70);
  slow(ok([account("a", { windows: [{ kind: "weekly", label: "week", used_pct: 40 }] })]));
  await settle();
  assert.equal(view.list[0].windows[0].used_pct, 70);
});

test("a second copy of the bar sees a refresh in flight and starts none", async () => {
  H.store = new Map();
  let finish;
  const answer = (args) => (args[0] === "refresh" ? new Promise((done) => { finish = done; }) : ok([account("a", { fetched_at: iso(Date.now()) })]));
  const first = await scripted(answer);
  first.view.refresh(first.cx);
  await settle();
  // The mod reloaded, or another window: a new view, same shared values.
  const second = await scripted(answer);
  second.view.refresh(second.cx);
  await settle();
  const button = find(openPopup(second.view), "cswap-usage-refresh");
  assert.ok(!("clicked" in button), "the second copy shows it busy");
  assert.ok([...all(button)].some((n) => n.spinning));
  assert.equal(refreshes(first.calls) + refreshes(second.calls), 1);
  finish(ok(""));
  await settle();
  assert.equal(H.store.get("cswap-status.refresh"), null);
  // The second copy reads the new numbers at its next tick.
  const before = second.calls.length;
  for (const tick of second.timers) tick(second.cx);
  await settle();
  assert.ok(second.calls.slice(before).includes("list --json"));
});

test("a claim past its deadline frees the refresh; an end never frees a newer claim", async () => {
  H.store = new Map([["cswap-status.refresh", { id: "gone", until: Date.now() - 1 }]]);
  const { view, calls, cx } = await scripted((args) => {
    if (args[0] === "refresh") H.store.set("cswap-status.refresh", { id: "newer", until: Date.now() + 60000 });
    return ok([account("a", { fetched_at: iso(Date.now()) })]);
  });
  view.refresh(cx);
  await settle();
  assert.equal(refreshes(calls), 1);
  assert.equal(H.store.get("cswap-status.refresh").id, "newer");
  H.store = new Map();
});

test("a throw after cswap answered still ends the refresh", async () => {
  H.store = new Map();
  const { view, cx } = await scripted(() => ok([account("a")]));
  view.take = () => { throw new Error("boom"); };
  view.refresh(cx);
  await settle();
  assert.equal(view.refreshing, false);
  assert.equal(H.store.get("cswap-status.refresh"), null);
});

test("an account cswap says it fetched is not reported as missed", async () => {
  H.store = new Map();
  // Its fetched_at is Claude Code's own, from before the click.
  const old = iso(Date.now() - 3 * 60000);
  const { view, cx } = await scripted((args) => (args[0] === "refresh"
    ? { code: 0, stdout: "\u2713 a          a                  \u2500\u2500\u2500   40%  in 3d\n", stderr: "" }
    : ok([account("a", { fetched_at: old })])));
  view.refresh(cx);
  await settle();
  assert.equal(view.note, null);
});

test("closing the popup with its command drops the refresh note", async () => {
  H.store = new Map();
  const { view, cx } = await scripted((args) => (args[0] === "refresh" ? { code: 1, stdout: "", stderr: "Error: locked" } : ok([account("a")])));
  view.render();
  H.wake("usage");
  await settle();
  assert.equal(view.open, "a");
  view.refresh(cx);
  await settle();
  assert.match(view.note.text, /locked/);
  H.wake("usage");
  await settle();
  assert.equal(view.open, null);
  assert.equal(view.note, null);
});
