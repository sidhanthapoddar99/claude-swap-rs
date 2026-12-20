// One name for an agent, wherever it is shown: the agents list, the pane
// header, the tab bar, the menus and dialogs. No herdr imports: node tests
// load it. cswap-agents, cswap-pane and cswap-tabs each carry this same file,
// since a mod cannot import another mod's; test/names.test.mjs keeps the
// copies equal.
//
// A name someone gave an agent lives in three places, and each rename writes
// one of them:
// - saved: this computer's record (`cswap.names`, shared()) and the
//   terminal's `cswap.name` label, which every computer reads. The agents
//   list's Rename dialog writes it. It is the only one an agent with no pane
//   has (hidden, asleep without a pane, a sub-agent), and the one other
//   computers see.
// - tab: the name of the tab an agent is alone in (`tab.rename`, the list's
//   Rename for such an agent, a double-click on the tab).
// - pane: the pane's name (`pane.rename`, herdr's Rename in the terminal menu).
// The agents list copies the newest rename into the other two (settleName),
// so they agree within a moment; until then every place reads them in the
// same order (givenName).

// This computer's record of names, { address: name }; "" is a name cleared
// here, which also hides the owner's label on another computer's terminal.
export const NAMES = "cswap.names";
// The label a terminal's own computer puts its name in.
export const NAME = "cswap.name";

// The terminal's title when it tells something: not empty, not the program,
// not a folder, a user@host prompt or cswap's own sleeper.
export function tellingTitle(raw, prog) {
  const live = (raw ?? "").replace(/^[^\p{L}\p{N}]+/u, "").trim();
  if (!live || live === prog?.name) return null;
  if (/^[~/]|^[A-Za-z]:\\/.test(live) || live.includes("@") || live.toLowerCase() === prog?.key) return null;
  if (/^cswap herdr sleeper\b/.test(live)) return null;
  return live;
}

// A tab's name when it names the agent alone in it: someone named the tab,
// and not after the agent's program. `programs`: the names that don't count
// (for a sleeper, the agent it holds, never cswap, which runs it).
export function tabName(tab, alone, programs = []) {
  const name = tab?.named && alone ? tab.name?.trim() : "";
  return name && !programs.includes(name) ? name : null;
}

// The saved name: one just given on this computer (`pending`, until its
// label comes back; "" when cleared), else this computer's record ("" a
// clear made here), else the label on the terminal, which its owner wrote.
export function savedName(address, k, names = null, pending = null) {
  if (pending?.has(address)) return pending.get(address) || null;
  if (names && typeof names[address] === "string") return names[address].trim() || null;
  const label = k?.labels?.[NAME];
  return typeof label === "string" && label.trim() ? label.trim() : null;
}

// A herdr name that names nothing: empty, a number, a tab id, the program.
export const isAutoName = (s, prog) => !s || /^\d+$/.test(s) || /^tb\d+$/.test(s) || (prog && s === prog);

// The tab in a terminal's `where` label ("space / tab"), when it is a name.
export function whereTab(k) {
  const parts = (k?.labels?.where ?? "").split(" / ");
  const t = parts.length > 1 ? parts.slice(1).join(" / ").trim() : "";
  return t && !isAutoName(t, k?.program?.name) ? t : null;
}

// What a tab name may be without naming the agent: its program's name, and
// for a sleeper (whose pane runs cswap) the agent it holds, by its
// `cswap.agent` label and that agent's usual name.
const AGENT_NAMES = { claude: "Claude Code", codex: "Codex", agy: "Antigravity", grok: "Grok" };
export function programNames(p, k, more = []) {
  const held = k?.labels?.["cswap.agent"];
  return [p?.program?.name, held, AGENT_NAMES[held], ...more].filter((n) => typeof n === "string" && n);
}

// The name someone gave it, the same order everywhere: saved, then its
// tab's name when it is alone in a named tab, then its pane's name.
export function givenName({ saved = null, tab = null, pane = null } = {}) {
  return saved?.trim() || tab?.trim() || pane?.trim() || null;
}

// An agent's name everywhere: the one someone gave it, else what it says of
// itself (a telling title of its pane or terminal, its hc name, the tab in
// its `where` label). Null when nothing names it: each place adds its own
// last word (the program's name, the address).
//   k: its terminal (terminals()), p: its pane or null, tab: that pane's tab,
//   alone: the only pane in that tab, names: shared(NAMES), pending: names
//   given here whose label has not come back, programs: more tab names that
//   are no name (programNames has the usual ones).
export function agentName({ address, k = null, p = null, tab = null, alone = false, names = null, pending = null, programs = null }) {
  const given = givenName({
    saved: savedName(address ?? k?.address ?? p?.terminal, k, names, pending),
    tab: tabName(tab, alone, programNames(p, k, programs ?? [])),
    pane: p?.name,
  });
  return given || tellingTitle(p?.title, p?.program) || k?.name?.trim() || tellingTitle(k?.title, k?.program) || whereTab(k) || null;
}

// ------------------------------------------------------------- keeping one

// The three places as they are for one agent with a pane: strings, "" for no
// name; `tab` is null when the agent is not alone in its tab, as the tab's
// name is then the tab's own.
export function nameSources({ address, k = null, p, tab = null, alone = false, names = null, pending = null, programs = null }) {
  return {
    saved: savedName(address, k, names, pending) ?? "",
    tab: alone && tab ? tabName(tab, true, programNames(p, k, programs ?? [])) ?? "" : null,
    pane: p?.name?.trim() ?? "",
  };
}

// How long a name the list wrote may take to show in its place.
export const NAME_WRITE_MS = 5000;

// What to write so the three places agree. `now`: nameSources() now;
// `seen`: what they were at the last look (null the first time).
// The place that changed since the last look holds the newest rename, a
// clear ("") too. With none or several changed, givenName's order decides:
// the saved name first, as it outlives restarts, sleep and hiding. For
// another computer's terminal (`remote`) its tab and pane come first: they
// live on that computer, whose own list keeps them as its label says, while
// the saved name here may be an old one of this computer's own.
// Options: `wrote`, { place: { value, from, at } }, the list's own writes
// not seen back yet (`from`: what the place showed before); `at`, now in ms; `noTab`, names a tab can't hold as the agent's
// (programNames): with such a name the tab is left unnamed, and never flips
// the name back.
// Returns { name, write: { place: name }, seen } (`seen` for the next look),
// with `write` empty when they agree.
export function settleName(now, seen = null, { wrote = null, at = Date.now(), noTab = [], remote = false } = {}) {
  // A write of ours still on its way counts as done, while its place shows
  // what it showed before: anything else there is a newer rename.
  const eff = { ...now };
  for (const key of Object.keys(eff)) {
    const w = wrote?.[key];
    if (eff[key] !== null && w && at - w.at < NAME_WRITE_MS && eff[key] === w.from) eff[key] = w.value;
  }
  const places = Object.keys(eff).filter((key) => eff[key] !== null);
  const changed = seen ? places.filter((key) => typeof seen[key] === "string" && eff[key] !== seen[key]) : [];
  const name = changed.length === 1 ? eff[changed[0]]
    : (remote ? eff.tab || eff.pane || eff.saved : givenName({ saved: eff.saved, tab: eff.tab, pane: eff.pane })) || "";
  const write = {};
  const next = { ...eff };
  for (const key of places) {
    const want = key === "tab" && noTab.includes(name) ? "" : name;
    if (eff[key] !== want) write[key] = want;
    next[key] = want;
  }
  return { name, write, seen: next };
}
