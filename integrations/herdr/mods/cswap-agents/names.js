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

// This computer's record for a terminal: a string, "" for "no name", when
// it has one; else undefined.
export function recordOf(address, names) {
  const r = names?.[address];
  return typeof r === "string" ? r.trim() : undefined;
}

// The name its owner put on a terminal (the `cswap.name` label), "" if none.
export const labelOf = (k) => (typeof k?.labels?.[NAME] === "string" ? k.labels[NAME].trim() : "");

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

// The name someone gave it, the same order everywhere. This computer's
// record, when it has one, is its answer, "" (no name) too: a rename, a
// clear or a pin (settleName) put it there. Else the owner's label, then
// its pane's name, then its tab's name when it is alone in a named tab (a
// tab may hold a name left from another terminal; a pane is its own).
export function givenName({ record = undefined, label = null, tab = null, pane = null } = {}) {
  if (typeof record === "string") return record.trim() || null;
  return label?.trim() || pane?.trim() || tab?.trim() || null;
}

// What a list row says of an agent alone in its tab: the name given to it;
// else, when this computer's record has its answer (a clear, or no name of
// its own), what it says of itself, never a tab name left from another;
// else the tab's own title.
export function loneTabLabel({ given = null, record = undefined, telling = null, program = null, tabTitle = "" }) {
  return given || (typeof record === "string" ? telling || program || "" : tabTitle);
}

// An agent's name everywhere: the one someone gave it, else what it says of
// itself (a telling title of its pane or terminal, its hc name, and with no
// pane the tab in its `where` label, where it was last). Null when nothing
// names it: each place adds its own last word (the program, the address).
//   k: its terminal (terminals()), p: its pane or null, tab: that pane's tab,
//   alone: the only pane in that tab, names: shared(NAMES), programs: more
//   tab names that are no name (programNames has the usual ones).
export function agentName({ address, k = null, p = null, tab = null, alone = false, names = null, programs = null }) {
  const given = givenName({
    record: recordOf(address ?? k?.address ?? p?.terminal, names),
    label: labelOf(k),
    tab: tabName(tab, alone, programNames(p, k, programs ?? [])),
    pane: p?.name,
  });
  return given || tellingTitle(p?.title, p?.program) || k?.name?.trim() || tellingTitle(k?.title, k?.program) || (p ? null : whereTab(k)) || null;
}

// ------------------------------------------------------------- keeping one
//
// The agents list keeps one name in every place it lives: this computer's
// record and the terminal's label, the tab when the agent is alone in it,
// and the pane. It carries a name from one place to the others only because
// someone renamed or cleared it there. A change no one made writes nothing:
// a first look (a reload, a machine back online), a tab that became the
// agent's alone when its neighbour left, a pane or tab that is another one,
// several places that changed to different names. In doubt nothing is
// written: a name not copied for a moment is harmless, one overwritten is
// lost. Another computer's terminal is its owner's: a change seen there only
// updates this computer's record, and only a rename given here goes to it.

// The places as they are for one terminal with a pane. `record`: this
// computer's (undefined when none), `label`: its owner's ("" none), `tab`:
// its tab's name, "" unnamed, null when the terminal is not alone in it;
// `tabId`, `paneId`: which tab and pane they are.
export function nameSources({ address, k = null, p, tab = null, alone = false, names = null, programs = null }) {
  return {
    record: recordOf(address, names),
    label: labelOf(k),
    tab: alone && tab ? tabName(tab, true, programNames(p, k, programs ?? [])) ?? "" : null,
    tabId: p?.tab ?? null,
    pane: p?.name?.trim() ?? "",
    paneId: p?.pane ?? null,
  };
}

// How long a tab or pane rename the list asked for may take to show.
export const NAME_WRITE_MS = 5000;

// What to write so the places agree. `now`: nameSources() now; `seen`: what
// they were at the last look (null the first time). Options: `wrote`,
// { tab: [{ value, at }], pane: [...] }, the list's own renames not seen
// back yet, oldest first; `at`, now in ms; `noTab`, names a tab can't hold
// as the agent's (programNames); `remote`, another computer's terminal.
// Returns { name, write, wrote, seen }: `name` the new name, or null when
// nobody renamed it; `write` { record, label, tab, pane } to write (record
// null: drop it); `wrote` and `seen` for the next look.
//
// A rename seen in one place goes to the others. With none, this
// computer's own terminal still gets its empty places filled when every
// place that has a name has the same one: that overwrites nothing.
//
// Another computer's terminal: its machine may run herdr's core alone, with
// no list there to keep its tab and pane alike. A rename here (the Rename
// dialog, or its tab or its pane alone) goes to the other of the two, never
// to its label. What comes from its owner (its label, or its tab and pane
// at once) only updates the record here.
export function settleName(now, seen = null, { wrote = null, at = Date.now(), noTab = [], remote = false } = {}) {
  const flying = {};
  for (const key of ["tab", "pane"]) flying[key] = (wrote?.[key] ?? []).filter((w) => at - w.at < NAME_WRITE_MS);
  // What a place will show once the renames of ours on their way land.
  const will = (key) => (flying[key].length ? flying[key].at(-1).value : now[key]);
  const write = {};
  const next = { ...now };
  const done = (name) => {
    for (const key of ["tab", "pane"]) if (key in write) flying[key] = [...flying[key], { value: write[key], at }];
    if ("record" in write) next.record = write.record ?? undefined;
    return { name, write, wrote: flying, seen: next };
  };
  // A record of another computer's terminal that says what its owner's label
  // says is not needed: dropped, so a later clear there is not hidden here.
  if (remote && now.record && now.record === now.label) write.record = null;
  const changed = {};
  const sameTab = seen && now.tabId === seen.tabId;
  if (seen) {
    if (typeof now.record === "string" && now.record !== seen.record) changed.record = now.record;
    if (remote && now.label !== seen.label) changed.label = now.label;
    if (sameTab && now.tab !== null && seen.tab !== null && now.tab !== seen.tab) changed.tab = now.tab;
    if (now.paneId === seen.paneId && now.pane !== seen.pane) changed.pane = now.pane;
    // A rename of ours showing up is no rename: it and those before it are done.
    for (const key of ["tab", "pane"]) {
      if (!(key in changed)) continue;
      const i = flying[key].findIndex((w) => w.value === changed[key]);
      if (i >= 0) { flying[key] = flying[key].slice(i + 1); delete changed[key]; }
    }
  }
  const values = new Set(Object.values(changed));
  if (values.size > 1) return done(null);
  if (values.size === 1) {
    const [name] = values;
    // Another computer's terminal: a change of its label is its owner's, and
    // goes nowhere else. (Its tab and pane changed together already agree.)
    const push = !remote || !("label" in changed);
    if (now.record !== name) {
      const record = remote && name && name === now.label ? null : name;
      if (record !== null || now.record !== undefined) write.record = record;
    }
    if (!remote && now.label !== name) write.label = name;
    if (push && now.tab !== null && will("tab") !== name && !noTab.includes(name)) write.tab = name;
    if (push && will("pane") !== name) write.pane = name;
    return done(name);
  }
  // Nobody renamed it. A tab that just became the agent's alone (its
  // neighbour left) may hold a name that is not the agent's.
  const tabIsNew = seen && (!sameTab || seen.tab === null);
  // An agent with no name of its own anywhere keeps none: "" in this
  // computer's record (no other computer reads it), so the tab's name never becomes it.
  if (tabIsNew && sameTab && now.tab && typeof now.record !== "string" && !now.label && !now.pane) {
    write.record = "";
    return done(null);
  }
  if (remote || now.record === "") return done(null);
  // This computer's own terminal: fill its empty places when the places
  // that have a name agree on it (a tab new to it is no source).
  const named = [now.record, now.label, now.pane, tabIsNew ? "" : now.tab].filter((v) => v);
  if (new Set(named).size !== 1) return done(null);
  const [fill] = named;
  if (now.record === undefined) write.record = fill;
  if (!now.label) write.label = fill;
  if (!will("pane")) write.pane = fill;
  if (now.tab !== null && !will("tab") && !noTab.includes(fill)) write.tab = fill;
  return done(null);
}
