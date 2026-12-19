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
}
const element = () => {
  const el = new Proxy(new Element(), { get: (o, k) => (k in o || typeof k === "symbol" ? o[k] : k === "then" ? undefined : () => el) });
  return el;
};
const path = () => new Proxy({}, { get: (_o, k) => (k === "build" ? () => ({}) : k === "then" ? undefined : () => path()) });
const H = (globalThis.statusStandIn = { element, path, exec: null, View: class {} });
globalThis.window = { paint_path: () => element(), viewport_size: () => ({ height: 900 }) };
const exportsOf = (all) => `const H = globalThis.statusStandIn;\n${Object.entries(all).map(([k, v]) => `export const ${k} = ${v};`).join("\n")}`;
const el = "() => H.element()";
const sources = {
  herdr: exportsOf({
    spaces: "() => []", agents: "() => []", keys: "() => []", run: "() => null", window: "() => ({ visible: true })",
    theme: "() => new Proxy({}, { get: () => '#101010' })", exec: "(...a) => H.exec(...a)", home: "() => '/home/me'",
    checking: "() => false", nextCommand: "() => new Promise(() => {})",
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
