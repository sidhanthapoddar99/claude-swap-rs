// One name for an agent at work: a rename from the agents list, a tab or the
// pane header reaches the other places, and the header and the tab bar show
// what the list shows. Stand-ins for herdr apply what the list asks of it.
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
const H = (globalThis.herdrStandIn = { store: new Map(), element, View: class {} });
const herdr = {
  shared: "(k) => H.store.get(k)",
  setShared: "(k, v) => { v == null ? H.store.delete(k) : H.store.set(k, structuredClone(v)); }",
  props: "() => H.props", checking: "() => false",
  spaces: "() => H.spaces", panes: "() => H.panes", terminals: "() => H.terminals", agents: "() => []", machines: "() => []",
  theme: "() => new Proxy({}, { get: () => '#000000' })",
  hc: "(args) => { H.did.push(['hc', ...args]); return Promise.resolve({ code: 0, stdout: '', stderr: '' }); }",
  run: "(name, args) => { H.did.push([name, args]); return null; }",
  openOverlay: "(spec) => { H.did.push(['open', spec]); return 'o1'; }",
  closeOverlay: "(id) => { H.did.push(['close', id]); return null; }",
  home: "() => '/home/me'", layout: "() => null", updates: "() => ({ app: {} })", window: "() => null",
  settings: "() => ({ zoom: 1 })",
};
herdr.layoutOptions = "() => ({})";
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
const { default: List } = await import("../mods/cswap-agents/main.js");
const { default: Header } = await import("../mods/cswap-pane/main.js");
const { default: TabBar } = await import("../mods/cswap-tabs/main.js");

const cx = {
  spawn: (f) => { f(cx); },
  stop_propagation() {},
  notify() {},
  timer: { after: (_ms, f) => { setImmediate(() => f(cx)); }, every: () => ({ cancel() {} }) },
};
const settle = async () => { for (let i = 0; i < 6; i++) await new Promise(setImmediate); };

// ------------------------------------------------------------------- herdr
const claude = { name: "Claude Code", key: "claude", agent: true };
const live = (address, over = {}) => ({ address, state: "live", program: claude, title: "", labels: {}, ...over });
const paneOf = (pane, terminal, tab, over = {}) => ({ pane, terminal, tab, name: null, title: "", program: claude, ...over });
const tabOf = (id, name = null) => ({ id, named: Boolean(name), name: name ?? "1" });

// herdr does what it was asked: tab and pane renames, and labels.
function apply() {
  for (const [what, ...rest] of H.did.splice(0)) {
    const args = rest[0];
    if (what === "tab.rename" && typeof args.name === "string") {
      const tb = H.spaces.flatMap((s) => s.tabs).find((x) => x.id === args.id);
      Object.assign(tb, args.name ? { named: true, name: args.name } : { named: false, name: "1" });
    } else if (what === "pane.rename") {
      H.panes.find((p) => p.pane === args.pane).name = args.name || null;
    } else if (what === "hc" && rest[0] === "label") {
      const k = H.terminals.find((x) => x.address === rest[1]);
      for (const kv of rest.slice(2)) { const [key, ...v] = kv.split("="); k.labels = { ...k.labels, [key]: v.join("=") }; }
    }
  }
}
// What the list wrote, by place, before herdr applies it.
function writes() {
  const out = {};
  for (const [what, ...rest] of H.did) {
    if (what === "tab.rename" || what === "pane.rename") out[what] = rest[0].name;
    if (what === "hc" && rest[0] === "label") out.label = rest.slice(2).join(" ");
  }
  return out;
}

let list;
// One look by the agents list, out of its draw.
async function look() {
  list.syncNames(H.panes, H.spaces, H.terminals, cx);
  await settle();
}
const record = (address) => H.store.get("cswap.names")?.[address];
const labelOf = (address) => H.terminals.find((k) => k.address === address).labels["cswap.name"];
const everywhere = (address, pane, tab) => [record(address), labelOf(address), H.panes.find((p) => p.pane === pane)?.name ?? null, tab ? H.spaces[0].tabs.find((x) => x.id === tab).name : undefined];

// A clock a minute on for each test: a name given in one test is no longer
// on its way in the next (decide.js pendingKept).
let clock = 1_700_000_000_000;
Date.now = () => clock;

beforeEach(() => {
  clock += 60_000;
  H.store.clear();
  H.did = [];
  H.props = {};
  H.spaces = [{ id: "s1", name: "work", tabs: [] }];
  H.panes = [];
  H.terminals = [];
  list = Object.create(List.prototype);
  list.asleep = new Map();
  // An empty look: names the last test gave are past their time now.
  list.syncNames([], [], [], cx);
});

// One agent alone in tab tb1, settled at the start.
async function alone(over = {}) {
  H.terminals.push(live("t1", over.k));
  H.spaces[0].tabs.push(tabOf("tb1", over.tab));
  H.panes.push(paneOf("p1", "t1", "tb1", over.p));
  await look();
  apply();
  await look();
  H.did.length = 0;
}

// -------------------------------------------------------------------- tests
test("sidebar Rename, alone in a tab: the tab is renamed, and the pane and saved name follow", async () => {
  await alone();
  H.props = { agentAddress: "t1", overlay: "o1" };
  List.prototype.rename.call(list, cx);
  // herdr asks the person for the tab's name.
  assert.deepEqual(H.did.find((d) => d[0] === "tab.rename"), ["tab.rename", { id: "tb1" }]);
  H.did.length = 0;
  H.spaces[0].tabs[0] = { id: "tb1", named: true, name: "night" };
  await look();
  assert.deepEqual(writes(), { label: "cswap.name=night", "pane.rename": "night" });
  apply();
  assert.deepEqual(everywhere("t1", "p1", "tb1"), ["night", "night", "night", "night"]);
});

test("sidebar Rename in a split: the dialog's name reaches the pane, and no tab", async () => {
  H.terminals.push(live("t1"), live("t2"));
  H.spaces[0].tabs.push(tabOf("tb1", "pair"));
  H.panes.push(paneOf("p1", "t1", "tb1", { name: "old" }), paneOf("p2", "t2", "tb1"));
  // The dialog starts with the name it shows, the pane's here, before any look.
  H.props = { agentAddress: "t1", overlay: "o1" };
  List.prototype.rename.call(list, cx);
  const dialog = H.did.find((d) => d[0] === "open")[1];
  assert.equal(dialog.props.value, "old");
  H.did.length = 0;
  await look();
  apply();
  // The dialog keeps the name; the list writes its label.
  H.props = { rename: "t1", overlay: "o1" };
  List.prototype.saveName.call({ text: "fixer" });
  list.takeJob = (key, _last, cx, f) => f(H.store.get(key), cx);
  list.takeRename(cx);
  await look();
  assert.deepEqual(writes(), { label: "cswap.name=fixer", "pane.rename": "fixer" });
  apply();
  assert.deepEqual(everywhere("t1", "p1", "tb1"), ["fixer", "fixer", "fixer", "pair"]);
});

test("a sub-agent, and a hidden agent: the saved name alone, and it reaches a pane later", async () => {
  H.terminals.push(live("t0"), live("t1", { parent: "t0" }));
  H.spaces[0].tabs.push(tabOf("tb1"));
  H.panes.push(paneOf("p1", "t1", "tb1"));
  await look();
  // A sub-agent alone in a tab gets the dialog, never the tab's rename.
  H.props = { agentAddress: "t1", overlay: "o1" };
  List.prototype.rename.call(list, cx);
  assert.equal(H.did.some((d) => d[0] === "tab.rename"), false);
  assert.equal(H.did.some((d) => d[0] === "open"), true);
  // Hidden, with no pane: Rename keeps the saved name, and nothing else is written.
  H.panes.length = 0;
  H.did.length = 0;
  H.props = { rename: "t1", overlay: "o1" };
  List.prototype.saveName.call({ text: "helper" });
  await look();
  assert.deepEqual(writes(), {});
  assert.equal(record("t1"), "helper");
  // Shown again: its pane and tab take the name.
  H.panes.push(paneOf("p9", "t1", "tb1"));
  await look();
  assert.deepEqual(writes(), { "tab.rename": "helper", "pane.rename": "helper" });
});

test("the header's Rename (herdr's pane.rename) reaches the saved name and the tab", async () => {
  await alone({ tab: "lead" });
  assert.deepEqual(everywhere("t1", "p1", "tb1"), ["lead", "lead", "lead", "lead"]);
  H.panes[0].name = "review";
  await look();
  apply();
  assert.deepEqual(everywhere("t1", "p1", "tb1"), ["review", "review", "review", "review"]);
});

test("a clear anywhere clears everywhere, and stays cleared", async () => {
  await alone({ tab: "lead" });
  H.panes[0].name = null;
  await look();
  apply();
  assert.deepEqual(everywhere("t1", "p1", "tb1"), ["", "", null, "1"]);
  await look();
  assert.deepEqual(writes(), {});
  // The Rename dialog with an empty name clears too.
  H.panes[0].name = "again";
  await look();
  apply();
  H.props = { rename: "t1", overlay: "o1" };
  List.prototype.saveName.call({ text: "  " });
  list.takeJob = (key, _last, cx, f) => f(H.store.get(key), cx);
  list.takeRename(cx);
  await look();
  apply();
  assert.deepEqual(everywhere("t1", "p1", "tb1"), ["", "", null, "1"]);
});

test("old state with three different names settles on the saved one, and holds", async () => {
  H.store.set("cswap.names", { t1: "saved" });
  H.terminals.push(live("t1", { labels: { "cswap.name": "saved" } }));
  H.spaces[0].tabs.push(tabOf("tb1", "tabby"));
  H.panes.push(paneOf("p1", "t1", "tb1", { name: "header" }));
  await look();
  assert.deepEqual(writes(), { "tab.rename": "saved", "pane.rename": "saved" });
  apply();
  for (let i = 0; i < 3; i++) await look();
  assert.deepEqual(writes(), {});
});

test("another computer's agent: its record changes here, never its label; a clear holds", async () => {
  H.terminals.push(live("vps/t3", { labels: { "cswap.name": "owner's" } }));
  H.spaces[0].tabs.push(tabOf("tb1"), tabOf("tb2"));
  H.panes.push(paneOf("p1", "vps/t3", "tb1", { name: "owner's" }), paneOf("p2", "vps/t4", "tb1"));
  await look();
  assert.deepEqual(writes(), {});
  H.panes[0].name = "mine";
  await look();
  assert.equal(record("vps/t3"), "mine");
  assert.equal(H.did.some((d) => d[0] === "hc"), false);
  H.panes[0].name = null;
  await look();
  assert.equal(record("vps/t3"), "");
  for (let i = 0; i < 2; i++) await look();
  assert.deepEqual(writes(), {});
  // Named again, then cleared in the Rename dialog: the clear holds against the owner's label.
  H.panes[0].name = "again";
  await look();
  apply();
  H.props = { rename: "vps/t3", overlay: "o1" };
  List.prototype.saveName.call({ text: "" });
  await look();
  apply();
  await look();
  assert.deepEqual([record("vps/t3"), H.panes[0].name], ["", null]);
  assert.equal(H.did.some((d) => d[0] === "hc"), false);
});

test("a sleeping agent: a tab named for the agent it holds is no name, and a rename still lands", async () => {
  const cswap = { name: "cswap", key: "cswap" };
  H.terminals.push(live("t1", { program: cswap, labels: { "cswap.agent": "claude", "cswap.asleep": "1" } }));
  list.asleep.set("t1", 1);
  H.spaces[0].tabs.push(tabOf("tb1", "Claude Code"));
  H.panes.push(paneOf("p1", "t1", "tb1", { program: cswap }));
  await look();
  assert.deepEqual(writes(), {});
  H.panes[0].name = "night";
  await look();
  apply();
  assert.deepEqual(everywhere("t1", "p1", "tb1"), ["night", "night", "night", "night"]);
});

// ---- shown names -----------------------------------------------------------

const strings = (el, out = []) => {
  if (el instanceof Element) for (const k of el.kids) typeof k === "string" ? out.push(k) : strings(k, out);
  return out;
};

test("the pane header and the tab bar show the name the list shows, in the same order", () => {
  H.store.set("cswap.names", { t1: "saved" });
  H.terminals.push(live("t1"));
  H.spaces[0].tabs.push({ ...tabOf("tb1", "tabby"), active: true });
  H.spaces[0].active = true;
  H.panes.push(paneOf("p1", "t1", "tb1", { name: "header" }));
  H.props = { pane: "p1" };
  const header = () => strings(Header.prototype.render.call(Object.create(Header.prototype)));
  const bar = () => strings(TabBar.prototype.render.call(Object.assign(Object.create(TabBar.prototype), { syncPanel() {}, scroll: { scroll_to_item() {} } })));
  assert.ok(header().includes("saved"), header().join("|"));
  assert.ok(bar().includes("saved"), bar().join("|"));
  // Without a saved name: the lone tab's, then the pane's.
  H.store.set("cswap.names", {});
  assert.ok(header().includes("tabby"), header().join("|"));
  assert.ok(bar().includes("tabby"), bar().join("|"));
  H.spaces[0].tabs[0] = { ...tabOf("tb1"), active: true };
  assert.ok(header().includes("header"), header().join("|"));
  assert.ok(bar().includes("header"), bar().join("|"));
});
