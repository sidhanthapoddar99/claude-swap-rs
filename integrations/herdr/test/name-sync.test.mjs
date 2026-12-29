// One name for an agent at work: a rename from the agents list, a tab or the
// pane header reaches the other places; a change nobody made writes nothing;
// another computer's terminal is its owner's. The header and the tab bar show
// what the list shows. Stand-ins for herdr apply what the list asks of it,
// and run a spawn as herdr does: its part before the first await at once,
// in the draw, and the rest later.
import { test, beforeEach } from "node:test";
import assert from "node:assert/strict";
import { registerHooks } from "node:module";

// ---------------------------------------------------------------- stand-ins
class Element {
  constructor() { this.kids = []; }
  child(x) { this.kids.push(x); return this; }
  children(xs) { this.kids.push(...xs); return this; }
  when(on, f) { return on ? f(this) : this; }
}
const element = () => {
  const el = new Proxy(new Element(), { get: (o, k) => (k in o || typeof k === "symbol" ? o[k] : k === "then" ? undefined : () => el) });
  for (const m of ["child", "children", "when"]) {
    const own = Element.prototype[m];
    el[m] = (...a) => { const r = own.apply(el, a); return m === "when" ? r : el; };
  }
  return el;
};
// `H.w`: the computer whose app is asking, with what it sees.
const H = (globalThis.herdrStandIn = { element, View: class {} });
const herdr = {
  shared: "(k) => H.w.store.get(k)",
  setShared: "(k, v) => { H.w.sets.push(k); v == null ? H.w.store.delete(k) : H.w.store.set(k, structuredClone(v)); }",
  props: "() => H.w.props", checking: "() => false",
  spaces: "() => H.w.spaces()", panes: "() => H.w.panes()", terminals: "() => H.w.terminals()", agents: "() => []",
  machines: "() => H.w.machines",
  theme: "() => new Proxy({}, { get: () => '#000000' })",
  hc: "(args) => { H.w.did.push(['hc', ...args]); return Promise.resolve({ code: 0, stdout: '', stderr: '' }); }",
  run: "(name, args) => { H.w.did.push([name, args]); return null; }",
  openOverlay: "(spec) => { H.w.did.push(['open', spec]); return 'o1'; }",
  closeOverlay: "(id) => { H.w.did.push(['close', id]); return null; }",
  home: "() => '/home/me'", layout: "() => null", updates: "() => ({ app: {} })", window: "() => null",
  settings: "() => ({ zoom: 1 })", layoutOptions: "() => ({})",
};
for (const name of ["exec", "notify", "focused", "nextCommand", "readTextFile", "setAgentOrder", "writeTextFile"]) herdr[name] = "() => null";
const exportsOf = (all) => `const H = globalThis.herdrStandIn;\n${Object.entries(all).map(([k, v]) => `export const ${k} = ${v};`).join("\n")}`;
const el = "() => H.element()";
const sources = {
  herdr: exportsOf(herdr),
  "gpui-kit": exportsOf({ div: el, svg: el, image: el, View: "H.View" }),
  "gpui-base": exportsOf({ v_flex: el, h_flex: el, InputState: "class {}", Input: "class {}", ScrollHandle: "class {}" }),
};
registerHooks({
  resolve: (name, ctx, next) => (name in sources ? { url: `standin:${name}`, shortCircuit: true } : next(name, ctx)),
  load: (url, ctx, next) => (url.startsWith("standin:") ? { format: "module", source: sources[url.slice(8)], shortCircuit: true } : next(url, ctx)),
});
// Each computer runs its own copy of the agents list.
const { default: List } = await import("../mods/cswap-agents/main.js?on=here");
const { default: OwnerList } = await import("../mods/cswap-agents/main.js?on=owner");
const { default: Header } = await import("../mods/cswap-pane/main.js");
const { default: TabBar } = await import("../mods/cswap-tabs/main.js");

// A spawn as herdr runs it: to its first await now, the rest when `later` runs.
const later = [];
const cx = {
  spawn: (f) => { f(cx); },
  sleep: () => new Promise((r) => later.push(r)),
  stop_propagation() {},
  notify() {},
  timer: { after: (_ms, f) => { setImmediate(() => f(cx)); }, every: () => ({ cancel() {} }) },
};
const settle = async () => { for (let i = 0; i < 6; i++) await new Promise(setImmediate); };
async function runLater() { while (later.length) { later.shift()(); await settle(); } }

// ------------------------------------------------------------------- herdr
const claude = { name: "Claude Code", key: "claude", agent: true };
const live = (address, over = {}) => ({ address, state: "live", program: claude, title: "", labels: {}, ...over });
const paneOf = (pane, terminal, tab, over = {}) => ({ pane, terminal, tab, name: null, title: "", program: claude, ...over });
const tabOf = (id, name = null) => ({ id, named: Boolean(name), name: name ?? "1" });

// A computer's herdr: its own terminals (`state`), or another's seen from
// here (`prefix`: "vps/", the same tabs and panes, addresses with the prefix).
function computer(state, prefix = "") {
  const add = (a) => (a && prefix ? prefix + a : a);
  return {
    state, prefix, store: new Map(), sets: [], did: [], props: {},
    machines: prefix ? [{ name: null, layout: "ready" }, { name: prefix.slice(0, -1), layout: "ready" }] : [{ name: null, layout: "ready" }],
    spaces: () => state.spaces,
    panes: () => state.panes.map((p) => (prefix ? { ...p, terminal: add(p.terminal) } : p)),
    terminals: () => state.terminals.map((k) => (prefix ? { ...k, address: add(k.address), parent: add(k.parent) } : k)),
  };
}
const herdrState = () => ({ spaces: [{ id: "s1", name: "work", tabs: [] }], panes: [], terminals: [] });

// herdr does what a computer asked: tab and pane renames, and labels.
function apply(w) {
  const bare = (a) => (w.prefix && a.startsWith(w.prefix) ? a.slice(w.prefix.length) : a);
  for (const [what, ...rest] of w.did.splice(0)) {
    const args = rest[0];
    if (what === "tab.rename" && typeof args.name === "string") {
      const tb = w.state.spaces.flatMap((s) => s.tabs).find((x) => x.id === args.id);
      Object.assign(tb, args.name ? { named: true, name: args.name } : { named: false, name: "1" });
    } else if (what === "pane.rename") {
      w.state.panes.find((p) => p.pane === args.pane).name = args.name || null;
    } else if (what === "hc" && rest[0] === "label") {
      const k = w.state.terminals.find((x) => x.address === bare(rest[1]));
      for (const kv of rest.slice(2)) { const [key, ...v] = kv.split("="); k.labels = { ...k.labels, [key]: v.join("=") }; }
    }
  }
}
// What a computer asked of herdr, by place, not yet applied.
function asked(w) {
  const out = {};
  for (const [what, ...rest] of w.did) {
    if (what === "tab.rename" || what === "pane.rename") out[what] = rest[0].name;
    if (what === "hc" && rest[0] === "label") out.label = rest.slice(2).join(" ");
  }
  return out;
}

let here, list;
const newList = (Kind = List) => Object.assign(Object.create(Kind.prototype), { asleep: new Map() });
// One draw of a list on a computer: the part in the draw, then (unless
// `held`) the rest of its spawn.
async function draw(l = list, w = here, { held = false } = {}) {
  H.w = w;
  l.syncNames(w.panes(), w.spaces(), w.terminals(), cx);
  if (held) return;
  await runLater();
  await settle();
}
// A draw, then herdr applies what it was asked.
async function look(l = list, w = here) { await draw(l, w); apply(w); }
const record = (address, w = here) => w.store.get("cswap.names")?.[address];
const labelOf = (address, w = here) => w.state.terminals.find((k) => k.address === address).labels["cswap.name"];
const paneName = (pane, w = here) => w.state.panes.find((p) => p.pane === pane)?.name ?? null;
const tabNamed = (tab, w = here) => w.state.spaces[0].tabs.find((x) => x.id === tab).name;
const paneOfHere = (pane) => here.state.panes.find((p) => p.pane === pane);
const strings = (el, out = []) => {
  if (el instanceof Element) for (const k of el.kids) typeof k === "string" ? out.push(k) : strings(k, out);
  return out;
};
const header = () => strings(Header.prototype.render.call(Object.create(Header.prototype)));
const tabBar = () => strings(TabBar.prototype.render.call(Object.assign(Object.create(TabBar.prototype), { syncPanel() {}, scroll: { scroll_to_item() {} } })));

// A clock a minute on for each test: a name given in one test is no longer
// on its way in the next (decide.js pendingKept).
let clock = 1_700_000_000_000;
Date.now = () => clock;

beforeEach(() => {
  clock += 60_000;
  later.length = 0;
  here = computer(herdrState());
  list = newList();
  // An empty draw: names the last test gave are past their time now.
  H.w = here;
  list.syncNames([], [], [], cx);
});

// One agent alone in tab tb1, seen once by the list.
async function alone({ k = {}, tab = null, p = {}, names = null } = {}) {
  if (names) here.store.set("cswap.names", names);
  here.state.terminals.push(live("t1", k));
  here.state.spaces[0].tabs.push(tabOf("tb1", tab));
  here.state.panes.push(paneOf("p1", "t1", "tb1", p));
  await look();
}
const named = (name) => ({ names: { t1: name }, k: { labels: { "cswap.name": name } }, tab: name, p: { name } });
const everywhere = (w = here, address = "t1") => [record(address, w), labelOf(address, w), paneName("p1", w), tabNamed("tb1", w)];

// -------------------------------------------------------------------- tests
test("sidebar Rename, alone in a tab: herdr asks for the tab's name, and the pane and saved name follow", async () => {
  await alone();
  here.props = { agentAddress: "t1", overlay: "o1" };
  List.prototype.rename.call(list, cx);
  assert.deepEqual(here.did.find((d) => d[0] === "tab.rename"), ["tab.rename", { id: "tb1" }]);
  here.did.length = 0;
  here.state.spaces[0].tabs[0] = { id: "tb1", named: true, name: "night" };
  await draw();
  assert.deepEqual(asked(here), { label: "cswap.name=night", "pane.rename": "night" });
  apply(here);
  assert.deepEqual(everywhere(), ["night", "night", "night", "night"]);
});

test("sidebar Rename in a split: the dialog starts from the shown name, and its name reaches the pane, no tab", async () => {
  here.state.terminals.push(live("t1"), live("t2"));
  here.state.spaces[0].tabs.push(tabOf("tb1", "pair"));
  here.state.panes.push(paneOf("p1", "t1", "tb1", { name: "old" }), paneOf("p2", "t2", "tb1"));
  here.props = { agentAddress: "t1", overlay: "o1" };
  List.prototype.rename.call(list, cx);
  assert.equal(here.did.find((d) => d[0] === "open")[1].props.value, "old");
  here.did.length = 0;
  await look();
  here.props = { rename: "t1", overlay: "o1" };
  List.prototype.saveName.call({ text: "fixer" });
  await draw();
  assert.deepEqual(asked(here), { label: "cswap.name=fixer", "pane.rename": "fixer" });
  apply(here);
  assert.deepEqual(everywhere(), ["fixer", "fixer", "fixer", "pair"]);
});

test("a sub-agent gets the dialog; a hidden agent keeps the saved name alone, and shown again its empty places take it", async () => {
  here.state.terminals.push(live("t0"), live("t1", { parent: "t0" }));
  here.state.spaces[0].tabs.push(tabOf("tb1"));
  here.state.panes.push(paneOf("p1", "t1", "tb1"));
  await look();
  here.props = { agentAddress: "t1", overlay: "o1" };
  List.prototype.rename.call(list, cx);
  assert.equal(here.did.some((d) => d[0] === "tab.rename"), false);
  assert.equal(here.did.some((d) => d[0] === "open"), true);
  here.did.length = 0;
  here.state.panes.length = 0;
  here.props = { rename: "t1", overlay: "o1" };
  List.prototype.saveName.call({ text: "helper" });
  await draw();
  assert.deepEqual(asked(here), {});
  assert.equal(record("t1"), "helper");
  // Shown again, in another pane: its empty places take the name, so a clear works from any of them.
  here.state.panes.push(paneOf("p9", "t1", "tb1"));
  await draw();
  assert.deepEqual(asked(here), { label: "cswap.name=helper", "tab.rename": "helper", "pane.rename": "helper" });
  H.w = here;
  here.props = { pane: "p9" };
  assert.ok(header().includes("helper"), header().join("|"));
});

test("the header's Rename (herdr's pane.rename) reaches the saved name, the label and the tab", async () => {
  await alone(named("lead"));
  paneOfHere("p1").name = "review";
  await look();
  assert.deepEqual(everywhere(), ["review", "review", "review", "review"]);
});

test("a clear anywhere clears everywhere, and stays cleared; also from the Rename dialog", async () => {
  await alone(named("lead"));
  paneOfHere("p1").name = null;
  await look();
  assert.deepEqual(everywhere(), ["", "", null, "1"]);
  await draw();
  assert.deepEqual(asked(here), {});
  paneOfHere("p1").name = "again";
  await look();
  assert.deepEqual(everywhere(), ["again", "again", "again", "again"]);
  here.props = { rename: "t1", overlay: "o1" };
  List.prototype.saveName.call({ text: "  " });
  await look();
  assert.deepEqual(everywhere(), ["", "", null, "1"]);
});

test("old state with three different names: nothing is written, and every place shows the saved one", async () => {
  await alone({ names: { t1: "saved" }, k: { labels: { "cswap.name": "saved" } }, tab: "tabby", p: { name: "header" } });
  await draw();
  assert.deepEqual(asked(here), {});
  assert.deepEqual(here.sets, []);
  H.w = here;
  here.props = { pane: "p1" };
  here.state.spaces[0].tabs[0].active = true;
  here.state.spaces[0].active = true;
  assert.ok(header().includes("saved"), header().join("|"));
  assert.ok(tabBar().includes("saved"), tabBar().join("|"));
});

test("a split that collapses writes no name: the agent that stays keeps its own, or none", async () => {
  // A named agent shares "review" with a shell; an unnamed shell shares "build-api" with a mod's pane.
  here.store.set("cswap.names", { t1: "lead" });
  const shell = { name: "zsh", key: "zsh" };
  here.state.terminals.push(live("t1", { labels: { "cswap.name": "lead" } }), live("t2", { program: shell }), live("t3", { program: shell }));
  here.state.spaces[0].tabs.push(tabOf("tb1", "review"), tabOf("tb2", "build-api"));
  here.state.panes.push(paneOf("p1", "t1", "tb1", { name: "lead" }), paneOf("p2", "t2", "tb1", { program: shell }),
    paneOf("p3", "t3", "tb2", { program: shell }), paneOf("p4", null, "tb2", { program: null }));
  await look();
  here.state.panes.splice(1, 1);
  here.state.panes.pop();
  here.sets.length = 0;
  await draw();
  assert.deepEqual(asked(here), {});
  assert.deepEqual([record("t1"), tabNamed("tb1"), paneName("p1")], ["lead", "review", "lead"]);
  // The shell keeps no name: a "" here says the tab's name is not its own; nothing else is written.
  assert.equal(record("t3"), "");
  assert.deepEqual(here.sets, ["cswap.names"]);
  assert.equal(labelOf("t3"), undefined);
  assert.equal(tabNamed("tb2"), "build-api");
  H.w = here;
  here.props = { pane: "p3" };
  assert.equal(header().includes("build-api"), false, header().join("|"));
});

test("cswap's own terminals keep their names: the list never renames a dashboard", async () => {
  const cswap = { name: "cswap", key: "cswap" };
  here.state.terminals.push(live("t1", { name: "cswap-dashboard", program: cswap }));
  here.state.spaces[0].tabs.push(tabOf("tb1", "Usage"));
  here.state.panes.push(paneOf("p1", "t1", "tb1", { program: cswap }));
  await look();
  paneOfHere("p1").name = "dash";
  await draw();
  assert.deepEqual(asked(here), {});
  assert.equal(record("t1"), undefined);
});

test("in the draw: every saved name in one setShared, and no label or rename until the draw is over", async () => {
  for (const n of [1, 2, 3]) {
    here.state.terminals.push(live(`t${n}`));
    here.state.spaces[0].tabs.push(tabOf(`tb${n}`));
    here.state.panes.push(paneOf(`p${n}`, `t${n}`, `tb${n}`));
  }
  await look();
  for (const n of [1, 2, 3]) paneOfHere(`p${n}`).name = `n${n}`;
  here.sets.length = 0;
  await draw(list, here, { held: true });
  assert.deepEqual(here.sets, ["cswap.names"]);
  assert.deepEqual(here.store.get("cswap.names"), { t1: "n1", t2: "n2", t3: "n3" });
  assert.deepEqual(here.did, []);
  // A draw before the rest runs asks nothing twice.
  await draw(list, here, { held: true });
  await runLater();
  await settle();
  assert.equal(here.did.filter((d) => d[0] === "tab.rename").length, 3);
  assert.equal(here.did.filter((d) => d[0] === "hc").length, 3);
});

test("two windows on one computer: a rename in one settles in both, with no flip back", async () => {
  await alone(named("lead"));
  const other = newList();
  await look(other);
  // A clear in the header; both lists draw before herdr applies anything.
  paneOfHere("p1").name = null;
  await draw(other);
  await draw(list);
  apply(here);
  for (let i = 0; i < 3; i++) { await look(list); await look(other); }
  assert.deepEqual(everywhere(), ["", "", null, "1"]);
  // A rename in a dialog.
  here.props = { rename: "t1", overlay: "o1" };
  List.prototype.saveName.call({ text: "night" });
  for (let i = 0; i < 3; i++) { await look(other); await look(list); }
  assert.deepEqual(everywhere(), ["night", "night", "night", "night"]);
});

// ---- two computers ---------------------------------------------------------
// The owner runs the terminal; the viewer shows it as "vps/t1".

async function twoComputers() {
  const owner = computer(herdrState());
  const viewer = computer(owner.state, "vps/");
  const mine = newList(OwnerList);
  H.w = owner;
  mine.syncNames([], [], [], cx);
  owner.store.set("cswap.names", { t1: "lead" });
  owner.state.terminals.push(live("t1", { labels: { "cswap.name": "lead" } }));
  owner.state.spaces[0].tabs.push(tabOf("tb1", "lead"));
  owner.state.panes.push(paneOf("p1", "t1", "tb1", { name: "lead" }));
  await look(mine, owner);
  await look(list, viewer);
  return { owner, viewer, mine };
}

test("two computers: a clear on the owner is not undone by the other computer", async () => {
  const { owner, viewer, mine } = await twoComputers();
  // A record the viewer kept from before.
  viewer.store.set("cswap.names", { "vps/t1": "lead" });
  await look(list, viewer);
  owner.state.panes[0].name = null;
  await look(mine, owner);
  for (let i = 0; i < 3; i++) { await look(list, viewer); await look(mine, owner); }
  assert.deepEqual(everywhere(owner), ["", "", null, "1"]);
  assert.deepEqual(viewer.did, []);
  assert.equal(record("vps/t1", viewer) ?? "", "");
});

test("two computers: after a restart the viewer pushes no old name back", async () => {
  const { owner, viewer, mine } = await twoComputers();
  viewer.store.set("cswap.names", { "vps/t1": "stale" });
  owner.state.panes[0].name = null;
  await look(mine, owner);
  await look(mine, owner);
  // The viewer starts again: a first look.
  list = newList();
  for (let i = 0; i < 3; i++) { await look(list, viewer); await look(mine, owner); }
  assert.deepEqual(everywhere(owner), ["", "", null, "1"]);
  assert.deepEqual(viewer.did, []);
});

test("two computers: a rename in the viewer's dialog reaches the owner, which keeps it", async () => {
  const { owner, viewer, mine } = await twoComputers();
  H.w = viewer;
  viewer.props = { rename: "vps/t1", overlay: "o1" };
  List.prototype.saveName.call({ text: "night" });
  for (let i = 0; i < 3; i++) { await look(list, viewer); await look(mine, owner); }
  assert.deepEqual(everywhere(owner), ["night", "night", "night", "night"]);
  assert.equal(viewer.did.some((d) => d[0] === "hc"), false);
  // Once the owner's label says it, the viewer's own copy goes.
  assert.equal(record("vps/t1", viewer), undefined);
});

test("two computers: a split collapsing on the owner moves no name on either", async () => {
  const { owner, viewer, mine } = await twoComputers();
  owner.state.terminals.push(live("t2"));
  owner.state.panes.push(paneOf("p2", "t2", "tb1"));
  owner.state.spaces[0].tabs[0].name = "review";
  for (let i = 0; i < 2; i++) { await look(mine, owner); await look(list, viewer); }
  owner.state.panes.pop();
  owner.did.length = 0;
  for (let i = 0; i < 3; i++) { await look(list, viewer); await look(mine, owner); }
  assert.deepEqual(everywhere(owner), ["lead", "lead", "lead", "review"]);
  assert.deepEqual(viewer.did, []);
});

test("two computers: while the owner's layout is not ready, nothing is written, and a rename lands after", async () => {
  const { owner, viewer, mine } = await twoComputers();
  viewer.machines[1].layout = "unavailable";
  H.w = viewer;
  viewer.props = { rename: "vps/t1", overlay: "o1" };
  List.prototype.saveName.call({ text: "new" });
  viewer.did.length = 0;
  clock += 10_000;
  await draw(list, viewer);
  assert.deepEqual(viewer.did, []);
  assert.equal(record("vps/t1", viewer), "new");
  // Its pane still shows the old name, long after: not a rename back.
  clock += 10_000;
  await draw(list, viewer);
  assert.deepEqual(viewer.did, []);
  assert.equal(record("vps/t1", viewer), "new");
  viewer.machines[1].layout = "ready";
  for (let i = 0; i < 2; i++) { await look(list, viewer); await look(mine, owner); }
  assert.deepEqual(everywhere(owner), ["new", "new", "new", "new"]);
});

test("a sleeping agent: a tab named for the agent it holds is no name, and a rename still lands", async () => {
  const cswap = { name: "cswap", key: "cswap" };
  here.state.terminals.push(live("t1", { program: cswap, labels: { "cswap.agent": "claude", "cswap.asleep": "1" } }));
  list.asleep.set("t1", 1);
  here.state.spaces[0].tabs.push(tabOf("tb1", "Claude Code"));
  here.state.panes.push(paneOf("p1", "t1", "tb1", { program: cswap }));
  await look();
  assert.deepEqual(asked(here), {});
  paneOfHere("p1").name = "night";
  await look();
  assert.deepEqual(everywhere(), ["night", "night", "night", "night"]);
});

test("the pane header and the tab bar show the name the list shows, in the same order", () => {
  H.w = here;
  here.store.set("cswap.names", { t1: "saved" });
  here.state.terminals.push(live("t1"));
  here.state.spaces[0].tabs.push({ ...tabOf("tb1", "tabby"), active: true });
  here.state.spaces[0].active = true;
  here.state.panes.push(paneOf("p1", "t1", "tb1", { name: "header" }));
  here.props = { pane: "p1" };
  assert.ok(header().includes("saved"), header().join("|"));
  assert.ok(tabBar().includes("saved"), tabBar().join("|"));
  // Without a record: the pane's, then the lone tab's.
  here.store.set("cswap.names", {});
  assert.ok(header().includes("header"), header().join("|"));
  assert.ok(tabBar().includes("header"), tabBar().join("|"));
  here.state.panes[0].name = null;
  assert.ok(header().includes("tabby"), header().join("|"));
  assert.ok(tabBar().includes("tabby"), tabBar().join("|"));
});

test("a draw that changes nothing the names read does no work", async () => {
  await alone(named("lead"));
  const seen = list.nameSeen;
  list.nameSeen = new Map([["sentinel", null]]);
  await draw();
  assert.ok(list.nameSeen.has("sentinel"));
  paneOfHere("p1").name = "review";
  await draw();
  assert.equal(list.nameSeen.has("sentinel"), false);
  assert.ok(seen);
});

// herdr stops a draw after some 50 ms, and each read of its live data copies
// the whole list: a read per row stopped the sidebar at a few dozen sub-agents.
function readsOf(w, drawIt) {
  const reads = {};
  for (const what of ["terminals", "panes", "spaces"]) {
    const own = w[what];
    w[what] = () => { reads[what] = (reads[what] ?? 0) + 1; return own(); };
  }
  return { drawn: drawIt(), reads };
}

test("the agents list reads herdr's data as often for 60 sub-agents as for 2, and names each", () => {
  const drawList = (count) => {
    const w = (H.w = computer(herdrState()));
    w.store.set("cswap.names", { s1: "first helper" });
    w.state.terminals.push(live("t0", { status: "working" }));
    for (let i = 1; i <= count; i++) w.state.terminals.push(live(`s${i}`, { parent: "t0", status: "working", labels: i === 2 ? { "cswap.name": "second helper" } : {} }));
    const l = Object.assign(newList(), {
      folded: Object.assign(new Set(), { sync() {} }), changed: {}, legacyPins: [], labelsAsked: new Set(), selected: new Set(),
      accountOf: new Map(), waking: new Map(), wakingAgent: new Map(), placeQueue: [], closed: [], closedKey: "", reopening: new Set(),
      asleepKey: "", lsAt: 0, justDraggedAt: 0, showHidden: true, tick: {},
    });
    return readsOf(w, () => strings(l.render(cx)));
  };
  globalThis.localStorage = { getItem: () => null, setItem() {}, removeItem() {} };
  try {
    const few = drawList(2);
    const many = drawList(60);
    assert.ok(many.drawn.includes("first helper") && many.drawn.includes("second helper"), many.drawn.join("|"));
    assert.equal(many.drawn.filter((x) => x === "Claude Code").length, 59);
    assert.deepEqual(many.reads, few.reads);
  } finally {
    delete globalThis.localStorage;
  }
});

test("another computer's agent named only here: the sidebar opens the dialog, and clears it", async () => {
  const owner = computer(herdrState());
  const viewer = computer(owner.state, "vps/");
  owner.state.terminals.push(live("t1"));
  owner.state.spaces[0].tabs.push(tabOf("tb1"));
  owner.state.panes.push(paneOf("p1", "t1", "tb1"));
  viewer.store.set("cswap.names", { "vps/t1": "mine" });
  await look(list, viewer);
  assert.deepEqual(viewer.did, []);
  H.w = viewer;
  viewer.props = { agentAddress: "vps/t1", overlay: "o1" };
  List.prototype.rename.call(list, cx);
  const open = viewer.did.find((d) => d[0] === "open");
  assert.ok(open, JSON.stringify(viewer.did));
  assert.equal(open[1].props.value, "mine");
  viewer.did.length = 0;
  viewer.props = { rename: "vps/t1", overlay: "o1" };
  List.prototype.saveName.call({ text: "" });
  viewer.did.length = 0;
  for (let i = 0; i < 3; i++) await look(list, viewer);
  assert.equal(record("vps/t1", viewer), "");
  H.w = viewer;
  viewer.props = { pane: "p1" };
  assert.ok(header().length > 0);
  assert.equal(header().includes("mine"), false, header().join("|"));
});

// ---- every way to rename or clear, in every situation ----------------------
// A person renames with one way, every place shows the name; then clears with
// one way, and no place names it. Ways: the sidebar's Rename (herdr's tab
// prompt or the dialog, as the list picks), the header's Rename (herdr's
// pane.rename prompt), the tab's own rename (a double-click on the tab, or
// F2: both herdr's tab.rename prompt). herdr's prompts start from the name
// the place holds, so clearing an empty place changes nothing.

const { agentName } = await import("../mods/cswap-agents/names.js");
const SITUATIONS = ["new", "named before, one place", "shown again", "sleeper woken", "restored", "remote, list there", "remote, no list there"];
const WAYS = { lone: ["sidebar", "header", "tab"], split: ["sidebar", "header"] };

// The person's side: `name` typed into the place a way renames.
async function rename(s, way, name) {
  const { viewer, address, l } = s;
  H.w = viewer;
  if (way === "header") { viewer.state.panes.find((p) => p.pane === "p1").name = name || null; return; }
  if (way === "tab") { Object.assign(viewer.state.spaces[0].tabs[0], name ? { named: true, name } : { named: false, name: "1" }); return; }
  viewer.did.length = 0;
  viewer.props = { agentAddress: address, overlay: "o1" };
  List.prototype.rename.call(l, cx);
  const asked_ = viewer.did.splice(0);
  if (asked_.some((d) => d[0] === "tab.rename")) return rename(s, "tab", name);
  const open = asked_.find((d) => d[0] === "open");
  assert.ok(open, "the sidebar opens a prompt or the dialog");
  viewer.props = { rename: address, overlay: "o1" };
  List.prototype.saveName.call({ text: name });
  viewer.did.length = 0;
  l.takeJob = (key, _last, cx, f) => f(viewer.store.get(key), cx);
  l.takeRename(cx);
  await settle();
}
async function rounds(s) {
  for (let i = 0; i < 4; i++) {
    await look(s.l, s.viewer);
    if (s.ownerList) await look(s.ownerList, s.owner);
  }
}
// What every place says: the owner's places, and what the person sees here.
function shown(s) {
  const { viewer, owner, address, layout } = s;
  H.w = viewer;
  const p = viewer.panes().find((x) => x.pane === "p1");
  const k = viewer.terminals().find((x) => x.address === address);
  const tab = viewer.spaces()[0].tabs[0];
  viewer.props = { pane: "p1" };
  return {
    list: agentName({ address, k, p, tab, alone: layout === "lone", names: viewer.store.get("cswap.names") }),
    header: strings(Header.prototype.render.call(Object.create(Header.prototype))),
    pane: owner.state.panes.find((x) => x.pane === "p1").name ?? "",
    tab: layout === "lone" ? (tab.named ? tab.name : "") : null,
    label: owner.state.terminals.find((x) => x.address === "t1").labels["cswap.name"] ?? "",
    record: owner.store.get("cswap.names")?.t1,
  };
}

async function situation(kind, layout) {
  const remote = kind.startsWith("remote");
  const owner = computer(herdrState());
  const viewer = remote ? computer(owner.state, "vps/") : owner;
  const st = owner.state;
  const cswap = { name: "cswap", key: "cswap" };
  const l = newList();
  const ownerList = kind === "remote, list there" ? newList(OwnerList) : null;
  H.w = viewer;
  l.syncNames([], [], [], cx);
  if (ownerList) { H.w = owner; ownerList.syncNames([], [], [], cx); }
  st.spaces[0].tabs.push(tabOf("tb1", layout === "split" ? "pair" : null));
  const k = live("t1");
  st.terminals.push(k);
  const pane = paneOf("p1", "t1", "tb1");
  if (kind === "named before, one place") {
    if (layout === "lone") Object.assign(st.spaces[0].tabs[0], { named: true, name: "deploy" });
    else pane.name = "deploy";
  }
  if (kind === "restored") k.labels = { "cswap.name": "deploy" };
  if (kind === "sleeper woken") {
    owner.store.set("cswap.names", { t1: "deploy" });
    k.program = cswap;
    k.labels = { "cswap.name": "deploy", "cswap.agent": "claude", "cswap.asleep": "1" };
    pane.program = cswap;
    pane.name = "deploy";
    if (layout === "lone") Object.assign(st.spaces[0].tabs[0], { named: true, name: "deploy" });
    l.asleep.set("t1", 1);
  }
  if (kind !== "shown again") st.panes.push(pane);
  if (layout === "split") { st.terminals.push(live("t2")); st.panes.push(paneOf("p2", "t2", "tb1")); }
  const s = { owner, viewer, l, ownerList, address: remote ? "vps/t1" : "t1", layout };
  await rounds(s);
  if (kind === "shown again") {
    // Renamed while hidden, then shown.
    H.w = viewer;
    viewer.props = { rename: "t1", overlay: "o1" };
    List.prototype.saveName.call({ text: "deploy" });
    l.takeJob = (key, _last, cx, f) => f(viewer.store.get(key), cx);
    l.takeRename(cx);
    await settle();
    apply(viewer);
    await rounds(s);
    st.panes.unshift(pane);
    await rounds(s);
  }
  if (kind === "sleeper woken") {
    k.program = claude;
    pane.program = claude;
    k.labels = { "cswap.name": "deploy" };
    l.asleep.delete("t1");
    await rounds(s);
  }
  return s;
}

for (const kind of SITUATIONS) {
  for (const layout of ["lone", "split"]) {
    for (const by of WAYS[layout]) {
      for (const clearBy of WAYS[layout]) {
        test(`${kind}, ${layout}: renamed by the ${by}, cleared by the ${clearBy}`, async () => {
          const s = await situation(kind, layout);
          const remote = kind.startsWith("remote");
          // Named before: every place has its old name once the list has looked.
          let now = shown(s);
          if (remote || kind === "new") assert.equal(givenName0(s), null);
          else {
            assert.equal(now.list, "deploy", JSON.stringify(now));
            assert.deepEqual([now.pane, now.label, now.record], ["deploy", "deploy", "deploy"], JSON.stringify(now));
            if (layout === "lone") assert.equal(now.tab, "deploy", JSON.stringify(now));
          }
          await rename(s, by, "night");
          await rounds(s);
          now = shown(s);
          assert.equal(now.list, "night", JSON.stringify(now));
          assert.ok(now.header.includes("night"), JSON.stringify(now));
          assert.equal(now.pane, "night", JSON.stringify(now));
          if (layout === "lone") assert.equal(now.tab, "night", JSON.stringify(now));
          else assert.equal(s.owner.state.spaces[0].tabs[0].name, "pair");
          if (!remote || s.ownerList) assert.deepEqual([now.label, now.record], ["night", "night"], JSON.stringify(now));
          else assert.deepEqual([now.label, now.record], ["", undefined], JSON.stringify(now));
          await rename(s, clearBy, "");
          await rounds(s);
          now = shown(s);
          assert.notEqual(now.list, "night", JSON.stringify(now));
          assert.equal(now.header.includes("night"), false, JSON.stringify(now));
          assert.equal(now.pane, "", JSON.stringify(now));
          if (layout === "lone") assert.equal(now.tab, "", JSON.stringify(now));
          if (!remote || s.ownerList) assert.equal(now.label, "", JSON.stringify(now));
          assert.equal(givenName0(s), null);
          // And it stays so.
          await rounds(s);
          assert.equal(givenName0(s), null);
        });
      }
    }
  }
}
function givenName0(s) {
  H.w = s.viewer;
  const p = s.viewer.panes().find((x) => x.pane === "p1");
  const k = s.viewer.terminals().find((x) => x.address === s.address);
  const tab = s.viewer.spaces()[0].tabs[0];
  const names = s.viewer.store.get("cswap.names");
  const name = agentName({ address: s.address, k, p: { ...p, title: "" }, tab, alone: s.layout === "lone", names });
  return name === (k.name?.trim() || null) ? null : name;
}
