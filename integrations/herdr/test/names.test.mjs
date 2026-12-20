// One name for an agent (names.js): the order every place reads its three
// places in, and how the agents list settles them on the newest rename.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { sleeperName } from "../mods/cswap-agents/decide.js";
import { NAME, NAME_WRITE_MS, agentName, givenName, nameSources, programNames, savedName, settleName, tabName } from "../mods/cswap-agents/names.js";

const read = (path) => readFileSync(new URL(path, import.meta.url), "utf8");

test("the agents list, the pane header and the tab bar carry the same names.js", () => {
  const one = read("../mods/cswap-agents/names.js");
  assert.equal(read("../mods/cswap-pane/names.js"), one);
  assert.equal(read("../mods/cswap-tabs/names.js"), one);
  const files = JSON.parse(read("../manifest.json")).files;
  for (const mod of ["cswap-agents", "cswap-pane", "cswap-tabs"]) assert.ok(files.includes(`mods/${mod}/names.js`), mod);
});

test("every place reads a given name in one order: saved, the lone tab's, the pane's", () => {
  assert.equal(givenName({ saved: "lead", tab: "tabby", pane: "header" }), "lead");
  assert.equal(givenName({ tab: "tabby", pane: "header" }), "tabby");
  assert.equal(givenName({ pane: " header " }), "header");
  assert.equal(givenName({ saved: " ", tab: "", pane: null }), null);
});

const claude = { name: "Claude Code", key: "claude", agent: true };
const term = (over = {}) => ({ address: "t1", state: "live", program: claude, title: "", labels: {}, ...over });
const pane = (over = {}) => ({ pane: "p1", terminal: "t1", tab: "tb1", name: null, title: "", program: claude, ...over });
const named = (name) => ({ id: "tb1", named: true, name });

test("a sleeping agent's row reads given names in the same order", () => {
  assert.equal(sleeperName({ address: "t1", tab: "tabby", saved: "lead", pane: "header" }), "lead");
  assert.equal(sleeperName({ address: "t1", tab: "tabby", pane: "header" }), "tabby");
  assert.equal(sleeperName({ address: "t1", pane: "header", terminal: "build-070" }), "header");
});

test("an agent's name: given first, then what it says of itself", () => {
  const k = term({ name: "build-070", title: "Fix the login" });
  // Saved beats the tab and the pane, however each was set.
  assert.equal(agentName({ address: "t1", k, p: pane({ name: "header" }), tab: named("tabby"), alone: true, names: { t1: "lead" } }), "lead");
  // A tab's name names the agent only when it is alone in the tab.
  assert.equal(agentName({ address: "t1", k, p: pane({ name: "header" }), tab: named("tabby"), alone: true }), "tabby");
  assert.equal(agentName({ address: "t1", k, p: pane({ name: "header" }), tab: named("tabby"), alone: false }), "header");
  // Nothing given: its pane's telling title, its hc name, its own title.
  assert.equal(agentName({ address: "t1", k, p: pane({ title: "✳ Review the patch" }), tab: named("2") }), "Review the patch");
  assert.equal(agentName({ address: "t1", k }), "build-070");
  assert.equal(agentName({ address: "t1", k: term({ title: "Fix the login" }) }), "Fix the login");
  assert.equal(agentName({ address: "t1", k: term() }), null);
  // No pane (hidden, a sub-agent): the saved name, or its owner's label.
  assert.equal(agentName({ address: "t1", k: term({ labels: { [NAME]: "from-owner" } }) }), "from-owner");
});

test("a clear made here hides the owner's label; one given here wins until its label comes back", () => {
  const k = term({ address: "vps/t3", labels: { [NAME]: "owner's" } });
  assert.equal(savedName("vps/t3", k, {}), "owner's");
  assert.equal(savedName("vps/t3", k, { "vps/t3": "" }), null);
  assert.equal(savedName("vps/t3", k, { "vps/t3": "mine" }), "mine");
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

test("the three places as they are: the tab only for an agent alone in it", () => {
  const k = term({ labels: { [NAME]: "lead" } });
  assert.deepEqual(nameSources({ address: "t1", k, p: pane({ name: "header" }), tab: named("tabby"), alone: true }), { saved: "lead", tab: "tabby", pane: "header" });
  assert.deepEqual(nameSources({ address: "t1", k, p: pane(), tab: named("tabby"), alone: false }), { saved: "lead", tab: null, pane: "" });
  assert.deepEqual(nameSources({ address: "t1", k: term(), p: pane(), tab: { id: "tb1", named: false, name: "1" }, alone: true }), { saved: "", tab: "", pane: "" });
});

// ---- settling on one name --------------------------------------------------------

const T = 1_000_000;
// Settle `now` after `seen`, and what the next look sees once herdr shows the writes.
const after = (now, seen, wrote = null, at = T, noTab = [], remote = false) => settleName(now, seen, { wrote, at, noTab, remote });

test("old state that disagrees settles on the saved name, the one that outlives restarts", () => {
  const r = after({ saved: "lead", tab: "tabby", pane: "header" }, null);
  assert.equal(r.name, "lead");
  assert.deepEqual(r.write, { tab: "lead", pane: "lead" });
  // No saved name: the tab's, then the pane's.
  assert.deepEqual(after({ saved: "", tab: "tabby", pane: "header" }, null).write, { saved: "tabby", pane: "tabby" });
  assert.deepEqual(after({ saved: "", tab: null, pane: "header" }, null).write, { saved: "header" });
  // Agreeing places, or none named: nothing to write.
  assert.deepEqual(after({ saved: "lead", tab: "lead", pane: "lead" }, null).write, {});
  assert.deepEqual(after({ saved: "", tab: "", pane: "" }, null).write, {});
});

test("another computer's terminal: its own tab and pane beat an old name saved here", () => {
  const r = after({ saved: "old", tab: null, pane: "renamed there" }, null, null, T, [], true);
  assert.equal(r.name, "renamed there");
  assert.deepEqual(r.write, { saved: "renamed there" });
  // A rename here still wins once it is seen.
  assert.deepEqual(after({ saved: "mine", tab: null, pane: "renamed there" }, r.seen, null, T, [], true).write, { pane: "mine" });
});

test("the newest rename wins, from the header, the tab or the Rename dialog", () => {
  const seen = { saved: "lead", tab: "lead", pane: "lead" };
  // Header (herdr's pane Rename).
  assert.deepEqual(after({ ...seen, pane: "review" }, seen).write, { saved: "review", tab: "review" });
  // The list's Rename for an agent alone in its tab renames the tab.
  assert.deepEqual(after({ ...seen, tab: "night" }, seen).write, { saved: "night", pane: "night" });
  // The Rename dialog (a split, a sub-agent shown in a pane): the saved name.
  const split = { saved: "lead", tab: null, pane: "lead" };
  assert.deepEqual(after({ ...split, saved: "fixer" }, split).write, { pane: "fixer" });
});

test("a clear is a rename too: every place goes back to the automatic name", () => {
  const seen = { saved: "lead", tab: "lead", pane: "lead" };
  const r = after({ ...seen, pane: "" }, seen);
  assert.equal(r.name, "");
  assert.deepEqual(r.write, { saved: "", tab: "" });
  assert.deepEqual(after({ ...seen, saved: "" }, seen).write, { tab: "", pane: "" });
});

test("a tab that becomes the agent's alone is no rename: the saved name stays", () => {
  const seen = { saved: "lead", tab: null, pane: "lead" };
  const r = after({ saved: "lead", tab: "someone else's", pane: "lead" }, seen);
  assert.equal(r.name, "lead");
  assert.deepEqual(r.write, { tab: "lead" });
});

test("writes on their way count as done, so the old name never flips back", () => {
  const seen = { saved: "lead", tab: "lead", pane: "lead" };
  const first = after({ ...seen, pane: "review" }, seen);
  const wrote = Object.fromEntries(Object.entries(first.write).map(([key, value]) => [key, { value, from: "lead", at: T }]));
  // herdr has not shown the tab rename yet; the record has the name already.
  const now = { saved: "review", tab: "lead", pane: "review" };
  assert.deepEqual(after(now, first.seen, wrote, T + 1000).write, {});
  // A write that never showed is given up on: the tab's own name wins again.
  const late = after(now, first.seen, wrote, T + NAME_WRITE_MS + 1);
  assert.equal(late.name, "lead");
  // A rename over a write on its way is newer, and wins.
  const over = after({ saved: "fixer", tab: "lead", pane: "review" }, first.seen, wrote, T + 1000);
  assert.equal(over.name, "fixer");
  assert.deepEqual(over.write, { tab: "fixer", pane: "fixer" });
});

test("a name a tab can't hold is left off the tab, and never flips the name back", () => {
  const seen = { saved: "lead", tab: "lead", pane: "lead" };
  const noTab = ["Claude Code"];
  const r = after({ ...seen, saved: "Claude Code" }, seen, null, T, noTab);
  assert.deepEqual(r.write, { tab: "", pane: "Claude Code" });
  // Later, with the tab unnamed as written: nothing moves.
  assert.deepEqual(after({ saved: "Claude Code", tab: "", pane: "Claude Code" }, r.seen, null, T + 60000, noTab).write, {});
});
