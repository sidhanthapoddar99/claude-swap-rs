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
    spaces: "() => H.spaces ?? []", agents: "() => H.agents ?? []", machines: "() => H.machines ?? []", keys: "() => []", run: "() => null", window: "() => ({ visible: true })",
    layoutOptions: "() => H.options ?? {}", theme: "() => new Proxy({}, { get: () => '#101010' })", exec: "(...a) => H.exec(...a)", home: "() => '/home/me'",
    checking: "() => false", shared: "(k) => H.store.get(k)", setShared: "(k, v) => { H.store.set(k, v); return null; }", hc: "() => Promise.resolve({ code: 0, stdout: JSON.stringify({ machines: H.hcMachines ?? [] }), stderr: '' })", nextCommand: "() => (H.commands?.length ? Promise.resolve(H.commands.shift()) : new Promise((r) => { H.wake = r; }))",
  }),
  "gpui-kit": exportsOf({ div: el, svg: el, View: "H.View", PathBuilder: "{ stroke: () => H.path(), fill: () => H.path() }" }),
  "gpui-base": exportsOf({ h_flex: el, v_flex: el, Popover: "{ new: (id) => H.element().id(id) }" }),
};
registerHooks({
  resolve: (name, ctx, next) => (name in sources ? { url: `standin:${name}`, shortCircuit: true } : next(name, ctx)),
  load: (url, ctx, next) => (url.startsWith("standin:") ? { format: "module", source: sources[url.slice(8)], shortCircuit: true } : next(url, ctx)),
});
const { default: Status } = await import("../mods/cswap-status/main.js");

const cx = { spawn: (f) => { f(cx); }, sleep: () => Promise.resolve(), notify() {}, timer: { every: () => ({ cancel() {} }) } };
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
const popovers = (node) => [...all(node)].filter((n) => typeof n.key === "string" && n.key.startsWith("cswap-usage") && "isOpen" in n);
// The rings drawn, by their account, and `more` for `+N`.
const rings = (node) => [...all(node)].map((n) => /^cswap-usage-(?:ring-(.+)|(more))$/.exec(n.key ?? "")).filter(Boolean).map((m) => m[1] ?? m[2]);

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
  assert.deepEqual(rings(drawn), ["a", "c"]);
});

test("one popup for the whole strip: any ring, any gap and +N open it", async () => {
  const view = await bar(ok([account("a"), account("b"), account("c")]));
  view.room = 50; // one ring and +2
  let drawn = view.render();
  assert.deepEqual(popovers(drawn).map((p) => p.key), ["cswap-usage"]);
  const [popover] = popovers(drawn);
  const strip = popover.kids[0];
  assert.equal(strip.key, "cswap-usage-strip", "the strip is what a click opens it by");
  assert.deepEqual(rings(drawn), ["a", "more"]);
  assert.deepEqual([...all(strip)].filter((n) => /^cswap-usage-(ring|more)/.test(n.key ?? "")).map((n) => n.key), ["cswap-usage-ring-a", "cswap-usage-more"]);
  assert.match(find(drawn, "cswap-usage-ring-a").tip, /a/, "each ring keeps its own hover");
  popover.opened(true, cx);
  await settle();
  assert.equal(popovers(view.render())[0].isOpen, true);
  popover.opened(false, cx);
  assert.equal(popovers(view.render())[0].isOpen, false);
});

test("an open popup stays through a resize or a new list, and closes when no ring is left", async () => {
  const view = await bar(ok([account("a"), account("b"), account("c")]));
  view.room = 50;
  view.open = true;
  view.render();
  view.room = 500;
  view.list = [account("b")];
  view.render();
  assert.equal(view.open, true);
  // No ring at all: closed, so it never opens by itself later.
  view.list = [];
  assert.deepEqual(popovers(view.render()), []);
  assert.equal(view.open, false);
  view.list = [account("b")];
  assert.equal(popovers(view.render())[0].isOpen, false);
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
  view.open = true;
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
  const tcx = { spawn: (f) => { Promise.resolve(f(tcx)).catch(() => {}); }, sleep: () => Promise.resolve(), notify() {}, timer: { every: (_ms, f) => { timers.push(f); return { cancel() {} }; } } };
  const view = new Status();
  view.init({}, tcx);
  await settle();
  view.room = 500;
  return { view, calls, timers, cx: tcx };
}
const find = (node, key) => [...all(node)].find((n) => n.key === key);
const openPopup = (view) => { view.open = true; return view.render(); };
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
  find(drawn, "cswap-usage").opened(true, cx);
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
  assert.ok([...all(button)].some((n) => "spinning" in n));
  view.refresh(cx);
  view.refresh(cx);
  await settle();
  assert.equal(refreshes(calls), 1);
  assert.equal(view.open, true);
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
  assert.equal(view.open, false);
  H.wake("refresh");
  await settle();
  assert.equal(view.open, true);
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
  assert.ok([...all(button)].some((n) => "spinning" in n));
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
  assert.equal(view.open, true);
  view.refresh(cx);
  await settle();
  assert.match(view.note.text, /locked/);
  H.wake("usage");
  await settle();
  assert.equal(view.open, false);
  assert.equal(view.note, null);
});

// ---- the shown space's machine ------------------------------------------------

const HERE = [{ id: "s1", active: true, machine: null }];
const VPS = [{ id: "s1", active: false, machine: null, tabs: [] }, { id: "vps/s2", active: true, machine: "vps", tabs: [] }];

// A bar over this computer and "vps": `answers.here(args)` and
// `answers.vps(args)` are what cswap does on each, `answers.find` what the
// lookup on vps does. Every call is kept as "here: list --json", "vps: find".
async function twoMachines(answers, spaces = HERE) {
  H.store = new Map();
  H.spaces = spaces;
  H.agents = [];
  H.machines = [];
  const calls = [];
  H.exec = async (bin, args, opts) => {
    const where = opts?.on ?? "here";
    if (args[0] === "--version") return { code: 0, stdout: "cswap 1", stderr: "" };
    if (bin === "sh") { calls.push(`${where}: find`); return answers.find ? answers.find() : { code: 0, stdout: "/opt/cswap/bin/cswap\n", stderr: "" }; }
    calls.push(`${where}: ${args.join(" ")}`);
    return answers[where](args);
  };
  const timers = [];
  const tcx = { spawn: (f) => { Promise.resolve(f(tcx)).catch(() => {}); }, sleep: () => Promise.resolve(), notify() {}, timer: { every: (_ms, f) => { timers.push(f); return { cancel() {} }; } } };
  const view = new Status();
  view.init({}, tcx);
  await settle();
  view.room = 500;
  const show = async (sp) => { H.spaces = sp; const drawn = view.render(tcx); await settle(); return drawn; };
  return { view, calls, timers, cx: tcx, show };
}
const far = (pct = 70) => ok([account("far", { windows: [{ kind: "weekly", label: "week", used_pct: pct, resets_at: iso(NOW + 2 * 86400000) }] })]);
const done = () => { H.spaces = undefined; H.agents = undefined; H.machines = undefined; H.store = new Map(); };

test("on another machine the bar shows that machine's accounts, title and agents", async () => {
  const { view, calls, show } = await twoMachines({ here: () => ok([account("a")]), vps: () => far() });
  H.agents = [{ address: "t1", status: "idle" }, { address: "vps/t7", status: "blocked" }, { address: "vps/t8", status: "idle" }];
  let drawn = view.render();
  assert.deepEqual(rings(drawn), ["a"]);
  assert.ok(texts(drawn).includes("1 agent"));
  assert.ok(!texts(drawn).some((x) => /need/.test(x)), "vps's blocked agent is not this computer's");
  await show(VPS);
  assert.deepEqual(calls, ["here: list --json", "vps: find", "vps: list --json"]);
  drawn = view.render();
  assert.deepEqual(rings(drawn), ["far"]);
  assert.ok(texts(drawn).includes("2 agents"));
  assert.ok(texts(drawn).includes("\u00b7 1 needs you"));
  drawn = openPopup(view);
  assert.ok(texts(drawn).includes("Usage \u00b7 vps"));
  assert.ok(texts(drawn).includes("70%"));
  // This computer's popup has no machine in its title.
  await show(HERE);
  assert.ok(texts(openPopup(view)).includes("Usage"));
  done();
});

test("a switch shows the machine's last numbers at once, then reads it again", async () => {
  let pct = 70;
  const { view, calls, cx, show } = await twoMachines({ here: () => ok([account("a")]), vps: () => far(pct) });
  await show(VPS);
  await show(HERE);
  // Back on vps a minute later: its last numbers are drawn before any answer.
  pct = 90;
  view.slot("vps").readAt = 0;
  H.spaces = VPS;
  const drawn = view.render(cx);
  assert.deepEqual(rings(drawn), ["far"]);
  assert.equal(view.list[0].windows[0].used_pct, 70);
  await settle();
  assert.equal(view.list[0].windows[0].used_pct, 90);
  // A machine read a moment ago is not read again on a quick switch back.
  const before = calls.length;
  await show(HERE);
  await show(VPS);
  assert.deepEqual(calls.slice(before), []);
  done();
});

test("an answer that comes back after a switch never shows on the other machine", async () => {
  let slow;
  const { view, show } = await twoMachines({ here: () => ok([account("a")]), vps: () => new Promise((r) => { slow = r; }) });
  await show(VPS);
  // The first read there is under way: a grey ring says so, with no spinner.
  const reading = view.render();
  assert.deepEqual(rings(reading), ["away"]);
  assert.equal(find(reading, "cswap-usage-ring-away").tip, "Reading usage on vps\u2026");
  assert.ok(![...all(reading)].some((n) => typeof n.spinning === "number"));
  await show(HERE);
  slow(far());
  await settle();
  assert.deepEqual(view.list.map((a) => a.key), ["a"]);
  assert.deepEqual(rings(view.render()), ["a"]);
  // It was vps's: kept there, for the next switch.
  assert.deepEqual(view.slot("vps").list.map((a) => a.key), ["far"]);

  // The other way: this computer's late answer while vps is shown.
  let late;
  view.slot(null).list = [account("a")];
  const s = await twoMachines({ here: () => new Promise((r) => { late = r; }), vps: () => far() });
  await s.show(VPS);
  late(ok([account("other")]));
  await settle();
  assert.deepEqual(rings(s.view.render()), ["far"]);
  done();
});

test("a machine that cannot be read: grey rings and one line on why, never 0%", async () => {
  let reach = true;
  const { view, cx, show } = await twoMachines({
    here: () => ok([account("a")]),
    vps: () => (reach ? far(0) : Promise.reject(new Error("Error: ssh: connect to host: Connection refused"))),
  });
  // Never read: one grey ring that says why.
  reach = false;
  await show(VPS);
  let drawn = view.render();
  assert.deepEqual(rings(drawn), ["away"]);
  const why = "vps cannot be reached: ssh: connect to host: Connection refused";
  assert.equal(find(drawn, "cswap-usage-ring-away").tip, why);
  drawn = openPopup(view);
  assert.ok(texts(drawn).includes(why));
  assert.ok(!texts(drawn).some((x) => /%/.test(x)), "no percentage at all");
  // Read once, then lost: its accounts stay as grey rings, with no numbers.
  reach = true;
  view.read(cx);
  await settle();
  assert.ok(texts(openPopup(view)).includes("0%"), "a real 0% reading shows");
  reach = false;
  view.read(cx);
  await settle();
  drawn = openPopup(view);
  assert.deepEqual(rings(drawn), ["far"]);
  assert.match(find(drawn, "cswap-usage-ring-far").tip, /Connection refused/);
  assert.ok(texts(drawn).includes(why));
  assert.ok(!texts(drawn).some((x) => /%/.test(x)));
  done();
});

test("off, no cswap, a cswap too old and no answer each say why", async (t) => {
  const said = async (answers, before = () => {}) => {
    const { view, show } = await twoMachines({ here: () => ok([account("a")]), ...answers });
    before();
    await show(VPS);
    const line = view.away();
    done();
    return line;
  };
  assert.equal(await said({ find: () => ({ code: 127, stdout: "", stderr: "" }), vps: () => far() }), "cswap is not installed on vps");
  assert.equal(await said({ vps: () => ({ code: 2, stdout: "", stderr: "error: unexpected argument '--json' found" }) }), "cswap on vps is too old for the bar: update it there");
  assert.equal(await said({ find: () => Promise.reject(new Error("unreachable")), vps: () => far() }, () => { H.machines = [{ name: null, layout: "ready" }, { name: "vps", layout: "unavailable" }]; }), "vps is off or out of reach");
  let now = Date.now();
  t.mock.method(Date, "now", () => now);
  assert.equal(await said({ vps: () => { now += 20000; return Promise.reject(new Error("timed out")); } }), "no answer from vps in 20 s");
});

test("a refresh runs on the shown machine, with that machine's own claim and line", async () => {
  let finish;
  const { view, calls, cx, show } = await twoMachines({
    here: (args) => (args[0] === "refresh" ? { code: 1, stdout: "", stderr: "Error: locked here" } : ok([account("a")])),
    vps: (args) => (args[0] === "refresh" ? new Promise((r) => { finish = r; }) : far()),
  });
  await show(VPS);
  view.refresh(cx);
  await settle();
  assert.ok(calls.includes("vps: refresh"));
  assert.equal(H.store.get("cswap-status.refresh@vps")?.until > Date.now(), true);
  assert.equal(H.store.get("cswap-status.refresh"), undefined);
  assert.ok([...all(find(openPopup(view), "cswap-usage-refresh"))].some((n) => "spinning" in n));
  // This computer is not busy: its refresh runs, and its line stays its own.
  await show(HERE);
  assert.equal(view.busy(), false);
  view.refresh(cx);
  await settle();
  assert.ok(calls.includes("here: refresh"));
  assert.match(view.note.text, /locked here/);
  await show(VPS);
  assert.equal(view.note, null);
  assert.equal(view.busy(), true);
  finish({ code: 0, stdout: "\u2713 far        far\n", stderr: "" });
  await settle();
  assert.equal(view.busy(), false);
  assert.equal(H.store.get("cswap-status.refresh@vps"), null);
  assert.equal(view.note, null);
  done();
});

// ---- review fixes ---------------------------------------------------------------

test("another window's refresh seen on one machine is that machine's to follow", async () => {
  const { view, calls, timers, cx, show } = await twoMachines({ here: () => ok([account("a")]), vps: () => far() });
  await show(VPS);
  // Another window refreshes vps; this one sees it in the popup.
  H.store.set("cswap-status.refresh@vps", { id: "other", until: Date.now() + 60000 });
  openPopup(view);
  await show(HERE);
  H.store.set("cswap-status.refresh@vps", null);
  const before = calls.length;
  // The 10 s tick (the first timer is the minute's read).
  timers[1](cx);
  await settle();
  // Not this computer's refresh: it is not read for it.
  assert.deepEqual(calls.slice(before), []);
  // Back on vps, at once, though its last read was a moment ago.
  await show(VPS);
  assert.deepEqual(calls.slice(before), ["vps: list --json"]);
  done();
});

test("a refresh that never ran does not wait for a read too, and its claim outlasts both", async () => {
  const { view, calls, cx, show } = await twoMachines({
    here: () => ok([account("a")]),
    vps: (args) => (args[0] === "refresh" ? Promise.reject(new Error("connection reset")) : far()),
  });
  await show(VPS);
  let claim = null;
  const set = H.store.set.bind(H.store);
  H.store.set = (k, v) => { if (k === "cswap-status.refresh@vps" && v) claim = v; return set(k, v); };
  const before = calls.length;
  const since = Date.now();
  view.refresh(cx);
  await settle();
  assert.deepEqual(calls.slice(before), ["vps: refresh"]);
  assert.equal(view.away(), "vps cannot be reached: connection reset");
  // Lookup, refresh and the read after it, plus room: 10 + 90 + 20 + 5 s.
  assert.ok(claim.until - since >= 125000 - 50, String(claim.until - since));
  done();
});

test("a partial refresh's line stays when the other machine's clock runs ahead", async () => {
  const ahead = Date.now() + 120000;
  let n = 0;
  const { view, cx, show } = await twoMachines({
    here: () => ok([account("a")]),
    vps: (args) => {
      if (args[0] === "refresh") return ok("");
      n += 1;
      return ok([
        account("one", { fetched_at: iso(n > 1 ? ahead : NOW - 3600000) }),
        account("two", { fetched_at: iso(NOW - 3600000), error: "rate limited", state: "stale" }),
      ]);
    },
  });
  await show(VPS);
  view.refresh(cx);
  await settle();
  const drawn = openPopup(view, "one");
  assert.ok(texts(drawn).includes("1 of 2 accounts not refreshed; they show their last numbers"));
  // A later fetch there still answers it.
  view.slot("vps").list = [account("one", { fetched_at: iso(ahead + 1000) }), account("two")];
  assert.ok(!texts(openPopup(view, "one")).some((x) => /not refreshed/.test(x)));
  done();
});

test("a read begun before a machine was found lost never clears why", async () => {
  let slow;
  let first = true;
  const { view, cx, show } = await twoMachines({
    here: () => ok([account("a")]),
    vps: (args) => {
      if (args[0] === "refresh") return Promise.reject(new Error("connection reset"));
      if (first) { first = false; return new Promise((r) => { slow = r; }); }
      return far();
    },
  });
  await show(VPS);
  view.slot("vps").list = JSON.parse(far().stdout);
  view.refresh(cx);
  await settle();
  assert.equal(view.away(), "vps cannot be reached: connection reset");
  slow(far());
  await settle();
  assert.equal(view.away(), "vps cannot be reached: connection reset");
  done();
});

test("with no numbers for a machine, the header shows no fetch time either", async () => {
  let reach = true;
  const { view, cx, show } = await twoMachines({
    here: () => ok([account("a")]),
    vps: () => (reach ? ok([account("far", { fetched_at: iso(Date.now() - 5 * 60000) })]) : Promise.reject(new Error("refused"))),
  });
  await show(VPS);
  assert.ok(texts(openPopup(view)).includes("5m ago"));
  reach = false;
  view.read(cx);
  await settle();
  const drawn = openPopup(view);
  assert.ok(texts(drawn).includes("vps cannot be reached: refused"));
  assert.ok(!texts(drawn).some((x) => /ago$|never fetched/.test(x)), texts(drawn).join(" | "));
  done();
});

// ---- one account's own refresh button ---------------------------------------

const buttonOf = (view, key) => find(openPopup(view), `cswap-usage-refresh-${key}`);
const spins = (node) => [...all(node)].some((n) => "spinning" in n);

test("an account's button refreshes that account and no other", async () => {
  H.store = new Map();
  let finish;
  let list = [account("a"), account("b")];
  const { view, calls, cx } = await scripted((args) => (args[0] === "refresh" ? new Promise((done) => { finish = done; }) : ok(list)));
  assert.equal(buttonOf(view, "a").tip, "Refresh a only");
  const before = calls.length;
  buttonOf(view, "a").clicked({}, cx);
  await settle();
  assert.deepEqual(calls.slice(before), ["refresh a"]);
  // Only that account is busy: the other and the header still take a click.
  assert.ok(spins(buttonOf(view, "a")) && !("clicked" in buttonOf(view, "a")));
  assert.ok(!spins(buttonOf(view, "b")) && "clicked" in buttonOf(view, "b"));
  assert.ok("clicked" in find(openPopup(view), "cswap-usage-refresh"));
  view.refreshOne(cx, account("a"));
  await settle();
  assert.deepEqual(calls.slice(before), ["refresh a"], "a second click asks nothing");
  assert.equal(H.store.get("cswap-status.refresh"), undefined, "the claim is the account's");
  assert.ok(H.store.get("cswap-status.refresh/a").until > Date.now());
  list = [account("a", { fetched_at: iso(Date.now()), windows: [{ kind: "weekly", label: "week", used_pct: 77 }] }), account("b")];
  finish({ code: 0, stdout: "\u2713 a          a   77%\n", stderr: "" });
  await settle();
  assert.deepEqual(calls.slice(before), ["refresh a", "list --json"]);
  assert.equal(view.list[0].windows[0].used_pct, 77);
  assert.equal(H.store.get("cswap-status.refresh/a"), null);
  assert.equal(view.note, null);
  assert.ok("clicked" in buttonOf(view, "a"));
});

test("two accounts refresh side by side, and an older list never undoes a newer one", async () => {
  H.store = new Map();
  const ends = {};
  const lists = [];
  let first = true;
  const { view, cx } = await scripted((args) => {
    if (args[0] === "refresh") return new Promise((done) => { ends[args[1]] = done; });
    if (first) { first = false; return ok([account("a"), account("b")]); }
    return new Promise((done) => { lists.push(done); });
  });
  buttonOf(view, "a").clicked({}, cx);
  buttonOf(view, "b").clicked({}, cx);
  await settle();
  assert.deepEqual([...view.pending()], ["a", "b"]);
  const used = (a, b) => ok([account("a", { windows: [{ kind: "weekly", used_pct: a }] }), account("b", { windows: [{ kind: "weekly", used_pct: b }] })]);
  ends.a(ok(""));
  await settle();
  ends.b(ok(""));
  await settle();
  // The list asked for after `b` comes back before the one after `a`.
  lists[1](used(71, 72));
  await settle();
  assert.deepEqual([...view.pending()], ["a"]);
  lists[0](used(71, 40));
  await settle();
  assert.deepEqual(view.list.map((a) => a.windows[0].used_pct), [71, 72]);
  assert.equal(view.pending().size, 0);
});

test("one account that could not be refreshed says why, once", async () => {
  H.store = new Map();
  let answer = { code: 1, stdout: "\u2717 a          a   rate limited\n", stderr: "Error: the fetch failed\n" };
  let row = account("a", { error: "rate limited", state: "stale" });
  const { view, cx } = await scripted((args) => (args[0] === "refresh" ? answer : ok([row])));
  view.refreshOne(cx, account("a"));
  await settle();
  assert.equal(view.note, null, "its own line says it");
  assert.ok(texts(openPopup(view)).includes("old: rate limited"));
  // At its limit, the account's line says nothing of the error.
  row = account("a", { error: "rate limited", state: "limit hit" });
  view.refreshOne(cx, account("a"));
  await settle();
  assert.equal(view.note.text, "a not refreshed: rate limited; showing its last numbers");
  // cswap itself failed.
  answer = { code: 1, stdout: "", stderr: "Error: the registry is locked\n" };
  view.refreshOne(cx, account("a"));
  await settle();
  assert.equal(view.note.text, "a not refreshed: the registry is locked; showing its last numbers");
  assert.equal(view.pending().size, 0);
});

test("a refresh of all shows each account as soon as it answered", async () => {
  H.store = new Map();
  let finish;
  let list = [account("fast", { asked_at: iso(NOW - 60000) }), account("slow", { asked_at: iso(NOW - 60000) })];
  const { view, calls, timers, cx } = await scripted((args) => (args[0] === "refresh" ? new Promise((done) => { finish = done; }) : ok(list)));
  const idle = timers.length;
  find(openPopup(view), "cswap-usage-refresh").clicked({}, cx);
  await settle();
  assert.deepEqual([...view.pending()], ["fast", "slow"]);
  assert.equal(timers.length, idle + 1);
  const look = async () => { timers[idle](cx); await settle(); };
  await look();
  assert.deepEqual([...view.pending()], ["fast", "slow"], "nobody answered yet");
  // Claude Code's own answer keeps its older fetched_at: asked_at tells.
  list = [account("fast", { asked_at: iso(Date.now()), windows: [{ kind: "weekly", used_pct: 55 }] }), list[1]];
  await look();
  assert.deepEqual([...view.pending()], ["slow"]);
  assert.equal(view.list[0].windows[0].used_pct, 55);
  assert.ok(!spins(buttonOf(view, "fast")) && spins(buttonOf(view, "slow")));
  assert.ok(spins(find(openPopup(view), "cswap-usage-refresh")), "the whole refresh still runs");
  assert.equal(refreshes(calls), 1);
  finish(ok(""));
  await settle();
  assert.equal(view.pending().size, 0);
  const before = calls.length;
  await look();
  assert.equal(calls.length, before, "no more looks once it ended");
});

test("another window's refresh of one account spins here, and its numbers are read after", async () => {
  H.store = new Map([["cswap-status.refresh/a", { id: "other", until: Date.now() + 60000 }]]);
  const { view, calls, timers, cx } = await scripted(() => ok([account("a"), account("b")]));
  assert.ok(spins(buttonOf(view, "a")) && !spins(buttonOf(view, "b")));
  H.store.set("cswap-status.refresh/a", null);
  const before = calls.length;
  timers[1](cx);
  await settle();
  assert.deepEqual(calls.slice(before), ["list --json"]);
  H.store = new Map();
});

test("an account's button on another machine asks that machine", async () => {
  const { view, calls, cx, show } = await twoMachines({ here: () => ok([account("a")]), vps: () => far() });
  await show(VPS);
  const before = calls.length;
  buttonOf(view, "far").clicked({}, cx);
  assert.ok(H.store.get("cswap-status.refresh/far@vps"));
  await settle();
  assert.deepEqual(calls.slice(before), ["vps: refresh far", "vps: list --json"]);
  done();
});

// ---- every machine in the bar ----------------------------------------------------

const { barMachines, shareRoom, temporaryOnes } = await import("../mods/cswap-status/bar.js");
const ALL = [{ name: null, layout: "ready" }, { name: "vps", layout: "ready" }, { name: "attic", layout: "unavailable" }];
const part = (drawn, m) => find(drawn, `cswap-bar-${m}`);
async function everyMachine(answers) {
  const s = await twoMachines(answers);
  H.machines = ALL;
  H.options = { bar_all_machines: true };
  s.view.wide = 1200;
  await s.show(HERE);
  return s;
}
const allDone = () => { H.options = undefined; H.hcMachines = undefined; done(); };

test("the machines of the bar: this computer first, then by name, and the shown one always", () => {
  assert.deepEqual(barMachines([{ name: "vps" }, { name: null }, { name: "attic" }]), [null, "attic", "vps"]);
  assert.deepEqual(barMachines([{ name: null }], "vps"), [null, "vps"]);
  assert.deepEqual(barMachines(null, null), [null]);
  assert.deepEqual(barMachines([{ name: null }, { name: "vps" }], null, ["sandbox", "vps"]), [null, "sandbox", "vps"]);
});

test("the machines share the room: the small ones whole, the rest evenly", () => {
  assert.deepEqual(shareRoom([19, 114], 500), [19, 114]);
  assert.deepEqual(shareRoom([200, 19, 200], 119), [50, 19, 50]);
  assert.deepEqual(shareRoom([19, 19], -40), [0, 0]);
  assert.deepEqual(shareRoom([], 100), []);
});

test("off by default: only the machine on screen, and no other machine is asked", async () => {
  const { view, calls } = await twoMachines({ here: () => ok([account("a")]), vps: () => far() });
  H.machines = ALL;
  const drawn = view.render();
  assert.equal(find(drawn, "cswap-bar"), undefined);
  assert.ok(!texts(drawn).includes("vps"));
  assert.deepEqual(calls, ["here: list --json"]);
  done();
});

test("on: each machine has its name, agents and rings, and one out of reach is not called", async () => {
  const { view, calls, timers } = await everyMachine({ here: () => ok([account("a")]), vps: () => far() });
  H.agents = [{ address: "t1", status: "idle" }, { address: "vps/t7", status: "blocked" }, { address: "vps/t8", status: "idle" }];
  assert.deepEqual(calls, ["here: list --json", "vps: find", "vps: list --json"]);
  const drawn = view.render();
  assert.deepEqual(rings(part(drawn, "")), ["a"]);
  assert.deepEqual(texts(part(drawn, "")).slice(0, 2), ["This computer", "1 agent"]);
  assert.deepEqual(rings(part(drawn, "vps")), ["far"]);
  assert.deepEqual(texts(part(drawn, "vps")).slice(0, 3), ["vps", "2 agents", "\u00b7 1 needs you"]);
  assert.deepEqual(rings(part(drawn, "attic")), ["away"]);
  assert.equal(find(part(drawn, "attic"), "cswap-usage-ring-away").tip, "attic is off or out of reach");
  assert.equal(new Set(popovers(drawn).map((p) => p.key)).size, 3);
  // The minute's read asks all that can answer.
  const before = calls.length;
  timers[0]({ ...cx, spawn: (f) => { f(cx); } });
  await settle();
  assert.deepEqual(calls.slice(before), ["here: list --json", "vps: list --json"]);
  allDone();
});

test("on: a machine's rings open its own popup, whose button refreshes that machine", async () => {
  const { view, calls, cx } = await everyMachine({
    here: () => ok([account("a")]),
    vps: (args) => (args[0] === "refresh" ? { code: 1, stdout: "", stderr: "Error: locked there" } : far()),
  });
  const popup = (m) => popovers(view.render()).find((p) => p.key === (m ? `cswap-usage@${m}` : "cswap-usage"));
  popup("vps").opened(true, cx);
  await settle();
  assert.deepEqual([popup(null).isOpen, popup("vps").isOpen], [false, true]);
  assert.ok(texts(popup("vps")).includes("Usage \u00b7 vps"));
  view.refresh(cx, "vps");
  await settle();
  assert.ok(calls.includes("vps: refresh") && !calls.includes("here: refresh"));
  assert.ok(texts(popup("vps")).some((x) => /locked there/.test(x)));
  // Another machine's opens in its place, whichever of the two is told first.
  popup(null).opened(true, cx);
  popup("vps").opened(false, cx);
  assert.deepEqual([popup(null).isOpen, popup("vps").isOpen], [true, false]);
  popup(null).opened(false, cx);
  assert.equal(view.open, false);
  // Its machine goes away: closed, not moved to another one.
  popup("vps").opened(true, cx);
  H.machines = [{ name: null, layout: "ready" }];
  view.render();
  assert.equal(view.open, false);
  allDone();
});

test("on: a temporary machine is in the bar while it is connected, though herdr's list leaves it out", async () => {
  assert.equal(temporaryOnes("not json"), null);
  assert.equal(temporaryOnes('{"error":"x"}'), null);
  H.hcMachines = [{ name: "vps", temporary: false, state: "connected" }, { name: "sandbox", temporary: true, state: "connected" }, { name: "old", temporary: true, state: "offline" }];
  const { view, calls, timers, cx } = await everyMachine({ here: () => ok([account("a")]), vps: () => far(), sandbox: () => ok([account("sb")]) });
  view.render(cx);
  await settle();
  assert.deepEqual(rings(part(view.render(cx), "sandbox")), ["sb"]);
  assert.equal(part(view.render(cx), "old"), undefined);
  assert.ok(calls.includes("sandbox: list --json"));
  // Gone at the next minute's look.
  H.hcMachines = [];
  timers[0](cx);
  await settle();
  assert.equal(part(view.render(cx), "sandbox"), undefined);
  allDone();
});

test("on, in a narrow bar: every machine keeps its name, and rings give way to +N", async () => {
  const many = ok(["a", "b", "c", "d", "e", "f"].map((k) => account(k)));
  const { view } = await everyMachine({ here: () => many, vps: () => far() });
  view.wide = 690;
  const drawn = view.render();
  assert.equal(rings(part(drawn, "")).at(-1), "more");
  assert.deepEqual(rings(part(drawn, "vps")), ["far"]);
  assert.ok(["This computer", "vps", "attic"].every((n) => texts(drawn).includes(n)));
  allDone();
});
