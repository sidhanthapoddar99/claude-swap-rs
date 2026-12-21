// One name for an agent (names.js): the order every place reads its three
// places in, and how the agents list settles them on the newest rename.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { sleeperName } from "../mods/cswap-agents/decide.js";
import { NAME, NAME_WRITE_MS, agentName, givenName, loneTabLabel, nameSources, programNames, savedName, settleName, tabName } from "../mods/cswap-agents/names.js";

const read = (path) => readFileSync(new URL(path, import.meta.url), "utf8");

test("the agents list, the pane header and the tab bar carry the same names.js", () => {
  const one = read("../mods/cswap-agents/names.js");
  assert.equal(read("../mods/cswap-pane/names.js"), one);
  assert.equal(read("../mods/cswap-tabs/names.js"), one);
  const files = JSON.parse(read("../manifest.json")).files;
  for (const mod of ["cswap-agents", "cswap-pane", "cswap-tabs"]) assert.ok(files.includes(`mods/${mod}/names.js`), mod);
});

test("every place reads a given name in one order: this computer's record, the label, the pane, the lone tab", () => {
  assert.equal(givenName({ record: "lead", label: "owner", pane: "header", tab: "tabby" }), "lead");
  // A record "" is this computer's answer too: no name.
  assert.equal(givenName({ record: "", label: "owner", pane: "header", tab: "tabby" }), null);
  assert.equal(givenName({ label: "owner", pane: "header", tab: "tabby" }), "owner");
  assert.equal(givenName({ pane: " header ", tab: "tabby" }), "header");
  assert.equal(givenName({ tab: "tabby" }), "tabby");
  assert.equal(givenName({ label: " ", tab: "", pane: null }), null);
});

test("a sleeping agent's row reads given names in the same order", () => {
  assert.equal(sleeperName({ address: "t1", tab: "tabby", saved: "lead", pane: "header" }), "lead");
  assert.equal(sleeperName({ address: "t1", tab: "tabby", pane: "header" }), "header");
  assert.equal(sleeperName({ address: "t1", tab: "tabby", terminal: "build-070" }), "tabby");
});

const claude = { name: "Claude Code", key: "claude", agent: true };
const term = (over = {}) => ({ address: "t1", state: "live", program: claude, title: "", labels: {}, ...over });
const pane = (over = {}) => ({ pane: "p1", terminal: "t1", tab: "tb1", name: null, title: "", program: claude, ...over });
const named = (name) => ({ id: "tb1", named: true, name });

test("an agent's name: given first, then what it says of itself", () => {
  const k = term({ name: "build-070", title: "Fix the login", labels: { where: "work / old place" } });
  assert.equal(agentName({ address: "t1", k, p: pane({ name: "header" }), tab: named("tabby"), alone: true, names: { t1: "lead" } }), "lead");
  assert.equal(agentName({ address: "t1", k, p: pane({ name: "header" }), tab: named("tabby"), alone: true }), "header");
  // A tab's name names the agent only when it is alone in the tab.
  assert.equal(agentName({ address: "t1", k, p: pane(), tab: named("tabby"), alone: true }), "tabby");
  assert.equal(agentName({ address: "t1", k, p: pane(), tab: named("tabby"), alone: false }), "build-070");
  // A record "" stops a leftover tab name; the agent says what it is.
  assert.equal(agentName({ address: "t1", k, p: pane(), tab: named("tabby"), alone: true, names: { t1: "" } }), "build-070");
  // Nothing given: its pane's telling title, its hc name, its own title.
  assert.equal(agentName({ address: "t1", k, p: pane({ title: "✳ Review the patch" }), tab: named("2") }), "Review the patch");
  assert.equal(agentName({ address: "t1", k: term({ title: "Fix the login" }) }), "Fix the login");
  // The `where` tab only for one with no pane: with a pane it is its tab now.
  assert.equal(agentName({ address: "t1", k: term({ labels: { where: "work / old place" } }) }), "old place");
  assert.equal(agentName({ address: "t1", k: term({ labels: { where: "work / old place" } }), p: pane() }), null);
  // No pane (hidden, a sub-agent): the record, or its owner's label.
  assert.equal(agentName({ address: "t1", k: term({ labels: { [NAME]: "from-owner" } }) }), "from-owner");
});

test("a list row for an agent alone in its tab: no leftover tab name once its record says", () => {
  assert.equal(loneTabLabel({ given: "lead", record: "lead", tabTitle: "review" }), "lead");
  assert.equal(loneTabLabel({ record: "", telling: "Fix the login", program: "zsh", tabTitle: "build-api" }), "Fix the login");
  assert.equal(loneTabLabel({ record: "", program: "zsh", tabTitle: "build-api" }), "zsh");
  // No record: the tab's own title, as before.
  assert.equal(loneTabLabel({ program: "zsh", tabTitle: "build-api" }), "build-api");
});

test("a clear made here hides the owner's label", () => {
  const k = term({ address: "vps/t3", labels: { [NAME]: "owner's" } });
  assert.equal(savedName("vps/t3", k, {}), "owner's");
  assert.equal(savedName("vps/t3", k, { "vps/t3": "" }), null);
  assert.equal(agentName({ address: "vps/t3", k, names: { "vps/t3": "" } }), null);
  assert.equal(savedName("vps/t3", k, { "vps/t3": "mine" }, new Map([["vps/t3", "newer"]])), "newer");
});

test("a tab named after the program, or after a sleeper's held agent, is no name", () => {
  const sleeper = term({ labels: { "cswap.agent": "claude" } });
  const cswapPane = pane({ program: { name: "cswap", key: "cswap" } });
  assert.deepEqual(programNames(cswapPane, sleeper), ["cswap", "claude", "Claude Code"]);
  assert.equal(tabName(named("Claude Code"), true, programNames(cswapPane, sleeper)), null);
  assert.equal(agentName({ address: "t1", k: sleeper, p: cswapPane, tab: named("Claude Code"), alone: true }), null);
  assert.equal(agentName({ address: "t1", k: sleeper, p: cswapPane, tab: named("night shift"), alone: true }), "night shift");
});

test("the places as they are: the tab only for an agent alone in it", () => {
  const k = term({ labels: { [NAME]: "lead" } });
  assert.deepEqual(nameSources({ address: "t1", k, p: pane({ name: "header" }), tab: named("tabby"), alone: true, names: { t1: "lead" } }),
    { record: "lead", label: "lead", tab: "tabby", tabId: "tb1", pane: "header", paneId: "p1" });
  assert.deepEqual(nameSources({ address: "t1", k: term(), p: pane(), tab: named("tabby"), alone: false }),
    { record: undefined, label: "", tab: null, tabId: "tb1", pane: "", paneId: "p1" });
});

// ---- settling on one name --------------------------------------------------------

const T = 1_000_000;
const at = (over = {}) => ({ record: "lead", label: "lead", tab: "lead", tabId: "tb1", pane: "lead", paneId: "p1", ...over });
const look = (now, seen, opts = {}) => settleName(now, seen, { at: T, ...opts });

test("a first look renames nothing: places that disagree stay as they are", () => {
  for (const now of [at({ tab: "tabby", pane: "header" }), at({ record: undefined, label: "", pane: "header", tab: "tabby" }), at({ record: "", label: "", pane: "header" })]) {
    const r = look(now, null);
    assert.equal(r.name, null);
    assert.deepEqual(r.write, {});
  }
});

test("empty places of this computer's terminal are filled with the one name the others agree on", () => {
  // Shown again, restored, or named before this update in one place only.
  assert.deepEqual(look(at({ tab: "", pane: "" }), null).write, { tab: "lead", pane: "lead" });
  assert.deepEqual(look(at({ record: undefined, label: "", pane: "" }), null).write, { record: "lead", label: "lead", pane: "lead" });
  assert.deepEqual(look(at({ record: undefined, label: "", tab: "" }), null).write, { record: "lead", label: "lead", tab: "lead" });
  assert.deepEqual(look(at({ record: undefined, tab: "", pane: "" }), null).write, { record: "lead", tab: "lead", pane: "lead" });
  // In a split, no tab; a name a tab can't hold, no tab.
  assert.deepEqual(look(at({ tab: null, pane: "" }), null).write, { pane: "lead" });
  assert.deepEqual(look(at({ record: "Claude Code", label: "Claude Code", tab: "", pane: "" }), null, { noTab: ["Claude Code"] }).write, { pane: "Claude Code" });
  // Moved into an unnamed tab of its own, later on.
  assert.deepEqual(look(at({ tab: "" }), at({ tab: null })).write, { tab: "lead" });
  // A tab new to it (moved into a tab named after its title, say) is no name to fill from.
  const blank = { record: undefined, label: "", tab: "Fix the login", tabId: "tb2", pane: "", paneId: "p1" };
  assert.deepEqual(look(blank, { ...blank, tabId: "tb1", tab: "" }).write, {});
  // A clear ("" in the record) fills nothing; nor does another computer's terminal.
  assert.deepEqual(look(at({ record: "", label: "", tab: "", pane: "lead" }), null).write, {});
  assert.deepEqual(look(at({ record: "mine", label: "", tab: "", pane: "" }), null, { remote: true }).write, {});
});

test("the newest rename goes everywhere: from the header, the tab or the Rename dialog", () => {
  const seen = at();
  assert.deepEqual(look(at({ pane: "review" }), seen).write, { record: "review", label: "review", tab: "review" });
  assert.deepEqual(look(at({ tab: "night" }), seen).write, { record: "night", label: "night", pane: "night" });
  assert.deepEqual(look(at({ record: "fixer" }), seen).write, { label: "fixer", tab: "fixer", pane: "fixer" });
  // In a split, no tab.
  const split = at({ tab: null });
  assert.deepEqual(look(at({ tab: null, record: "fixer" }), split).write, { label: "fixer", pane: "fixer" });
});

test("places that change together to one name are one rename; to different names, doubt: nothing", () => {
  const seen = at();
  // A clear that arrives in the tab and the pane at once (another window, another computer).
  const r = look(at({ tab: "", pane: "" }), seen);
  assert.equal(r.name, "");
  assert.deepEqual(r.write, { record: "", label: "" });
  assert.deepEqual(look(at({ tab: "a", pane: "b" }), seen).write, {});
});

test("a clear is a rename too, and stays cleared", () => {
  const seen = at();
  const r = look(at({ pane: "" }), seen);
  assert.deepEqual(r.write, { record: "", label: "", tab: "" });
  const settled = at({ record: "", label: "", tab: "", pane: "" });
  assert.deepEqual(look(settled, r.seen, { wrote: r.wrote }).write, {});
});

test("a tab that becomes the agent's alone is no rename: nobody's name moves", () => {
  // A named agent keeps its name; the group tab keeps its own.
  const named_ = look(at({ tab: "review" }), at({ tab: null }));
  assert.equal(named_.name, null);
  assert.deepEqual(named_.write, {});
  // The same on another computer: nothing goes to the owner.
  assert.deepEqual(look(at({ record: undefined, tab: "review" }), at({ record: undefined, tab: null }), { remote: true }).write, {});
  // An unnamed shell left alone in "build-api" keeps no name: "" in the record, nothing else.
  const blank = { record: undefined, label: "", tab: "build-api", tabId: "tb1", pane: "", paneId: "p1" };
  const r = look(blank, { ...blank, tab: null });
  assert.deepEqual(r.write, { record: "" });
  assert.equal(givenName({ record: r.seen.record, tab: "build-api" }), null);
});

test("another tab or pane is no rename", () => {
  assert.deepEqual(look(at({ tabId: "tb2", tab: "other" }), at()).write, {});
  assert.deepEqual(look(at({ paneId: "p2", pane: "other" }), at()).write, {});
  // An empty new pane is only filled.
  assert.deepEqual(look(at({ paneId: "p2", pane: "" }), at()), { name: null, write: { pane: "lead" }, wrote: { tab: [], pane: [{ value: "lead", at: T }] }, seen: at({ paneId: "p2", pane: "" }) });
});

test("another computer's terminal: its owner's changes only update the record here", () => {
  const seen = at({ record: undefined });
  // Cleared there: the tab, pane and label arrive cleared together.
  const r = look(at({ record: "lead", label: "", tab: "", pane: "" }), at({ record: "lead" }), { remote: true });
  assert.equal(r.name, "");
  assert.deepEqual(r.write, { record: "" });
  // Its owner's label arrives before its tab and pane: nothing goes back to it.
  assert.deepEqual(look(at({ record: undefined, label: "review", tab: "lead", pane: "lead" }), at({ record: undefined }), { remote: true }).write, {});
  // Its owner renamed it: the label, or the tab and pane at once. Only the record here.
  assert.deepEqual(look(at({ record: undefined, label: "review", tab: "review", pane: "review" }), seen, { remote: true }).write, {});
  assert.deepEqual(look(at({ record: undefined, label: "", tab: "review", pane: "review" }), { ...seen, label: "" }, { remote: true }).write, { record: "review" });
  // A rename here in one place (its header, or its tab), with no list there: the other place, never the label.
  assert.deepEqual(look(at({ record: undefined, label: "", pane: "review" }), { ...seen, label: "" }, { remote: true }).write, { record: "review", tab: "review" });
  assert.deepEqual(look(at({ record: undefined, label: "", tab: "review" }), { ...seen, label: "" }, { remote: true }).write, { record: "review", pane: "review" });
  // A rename given here in the Rename dialog goes to its tab and pane, never its label.
  assert.deepEqual(look(at({ record: "mine" }), at({ record: undefined }), { remote: true }).write, { tab: "mine", pane: "mine" });
  // A record that says what the owner's label says is dropped, so a later clear there is not hidden here.
  const dropped = look(at(), null, { remote: true });
  assert.deepEqual(dropped.write, { record: null });
  assert.equal(dropped.seen.record, undefined);
  // After a restart here, a clear made there is not pushed back: a first look writes no name.
  assert.deepEqual(look(at({ record: undefined, label: "", tab: "", pane: "" }), null, { remote: true }).write, {});
});

test("renames of ours showing up are no renames, also A, B, A in a row", () => {
  const rm = (over) => at({ label: "", ...over });
  const r1 = look(rm({ record: "review" }), rm({ record: undefined }), { remote: true });
  assert.deepEqual(r1.write, { tab: "review", pane: "review" });
  const r2 = look(rm({ record: "lead" }), r1.seen, { remote: true, wrote: r1.wrote, at: T + 100 });
  assert.deepEqual(r2.write, { tab: "lead", pane: "lead" });
  // The first rename shows up: an echo, not a rename back to "review".
  const r3 = look(rm({ record: "lead", tab: "review", pane: "review" }), r2.seen, { remote: true, wrote: r2.wrote, at: T + 200 });
  assert.equal(r3.name, null);
  assert.deepEqual(r3.write, {});
  const r4 = look(rm({ record: "lead" }), r3.seen, { remote: true, wrote: r3.wrote, at: T + 300 });
  assert.equal(r4.name, null);
  assert.deepEqual(r4.wrote, { tab: [], pane: [] });
  // A rename that shows after its time is a rename.
  const late = look(rm({ record: "lead", pane: "review" }), r2.seen, { remote: true, wrote: r2.wrote, at: T + 100 + NAME_WRITE_MS + 1 });
  assert.equal(late.name, "review");
  assert.deepEqual(late.write, { record: "review", tab: "review" });
});

test("a name a tab can't hold is left off the tab", () => {
  const r = look(at({ record: "Claude Code" }), at(), { noTab: ["Claude Code"] });
  assert.deepEqual(r.write, { label: "Claude Code", pane: "Claude Code" });
});
