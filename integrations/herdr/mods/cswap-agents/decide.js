// The agents list's decisions about one row, as plain functions of herdr's
// data: whether a terminal sleeps, which agent it holds, what it is called,
// which agents this computer pins, which labels this computer fixes on its own
// terminals, and the list's spacing. Nothing here imports herdr, so
// `node --test integrations/herdr/test/*.test.mjs` checks them without a window.
//
// Another computer (a Mac with this one added as a machine) sees this
// computer's terminals only through herdr: their status, program, title and
// labels. It cannot read this computer's files or ask its cswap. So what a
// row needs from here travels as a terminal label, and every viewer reads it.

// Labels on a terminal. Set on the terminal's own computer, read everywhere.
// When it fell asleep, in seconds since 1970. cswap's sleeper sets and clears it.
export const ASLEEP = "cswap.asleep";
// The agent a cswap terminal holds: "claude", "codex", "agy" or "grok". The
// sleeper sets it; the list on the terminal's own computer adds it to older sleepers.
export const AGENT = "cswap.agent";
// The name an agents list gave the agent (Rename, or kept when it left its tab).
export const NAME = "cswap.name";
// Herdr's own pin. Herdr's phone app and its own lists read it, so this list
// never writes or clears it: it only takes it over once (inheritedPins).
export const HERDR_PIN = "herdr.pinned";

// This computer's own state, in herdr's shared store (this computer only).
// Pinned agents: { address: ms when pinned }.
export const PINS = "cswap.pins";
// This computer's pin on its own terminal, for its cswap, which cannot read
// the shared store (`PIN_LABEL` in src/herdr_sleep.rs): the ms it was pinned.
// No list shows it, so a pin still shows only on the computer that made it.
export const PINNED = "cswap.pinned";
// A restore puts this on the new terminal of a pinned agent whose own one is
// gone (`PIN_MOVED_LABEL` in src/herdr_sleep.rs): the ms it was carried. The
// list takes it over as a pin (carriedPins), then clears it (labelChores).
export const PIN_MOVED = "cswap.pin.moved";
// Set once the herdr.pinned labels and older pins were taken over.
export const PINS_INHERITED = "cswap.pins.inherited";
// Set once this computer's kept names were written onto its terminals.
export const NAMES_LABELLED = "cswap.names.labelled";

export const REPORTED = new Set(["working", "blocked", "done", "idle", "error"]);
// A wake shows "waking…" until the agent reports, at most this long.
export const WAKE_MAX_MS = 20000;
// The key that wakes a sleeper without sending any draft typed in it (as
// `WAKE_KEY` in src/herdr_sleep.rs). `hc keys` presses it on any computer.
export const WAKE_KEY = "ctrl+w";
// An asleep label this old on an agent that reports a status is left over: a
// sleeper never reports one, and a fresh label may still race the status clearing.
export const STALE_ASLEEP_S = 60;

// "vps/t7" is on the machine "vps"; "t7" is on this computer (null).
export const machineOf = (address) => (typeof address === "string" && address.includes("/") ? address.split("/")[0] : null);

// When it fell asleep (seconds), 0 for a label that is not a time, null for none.
export function asleepSince(k) {
  const v = k?.labels?.[ASLEEP];
  return v ? Number(v) || 0 : null;
}

// ------------------------------------------------------------------- sleep

// Whether a live terminal is a sleeping agent, as this computer can tell.
// A sleeper runs cswap, which reports no status. So any sign of a running
// agent wins over the label: a reported status, a row in agents(), or an agent
// program in front. While this list wakes it (`wokeAt`), only the agent's own
// report counts, so the row never drops out between the wake and that report.
// On this computer the label is checked against cswap's own look (`ls`: the
// terminals `cswap herdr ls` saw asleep, at `lsAt` ms): a label it did not see,
// set before it looked, was left by a sleeper that died. Another computer's
// cswap can't be asked, so there the label decides.
// `waking`: still within the wake's time; `expired`: a wake that ran out.
export function sleepState(k, { listed = null, ls = null, lsAt = 0, wokeAt = null, now = Date.now() } = {}) {
  const waking = wokeAt != null && now - wokeAt < WAKE_MAX_MS;
  const expired = wokeAt != null && !waking;
  const reported = REPORTED.has(k?.status) || Boolean(listed?.has(k?.address));
  if (reported || (Boolean(k?.program?.agent) && wokeAt == null)) return { asleep: false, at: null, reported, waking: false, expired };
  const at = asleepSince(k);
  const remote = machineOf(k?.address) !== null;
  const seen = !remote && Boolean(ls?.has(k?.address));
  const fresh = at != null && (remote || !ls || at * 1000 > lsAt - 5000);
  return { asleep: seen || fresh || waking, at, reported, waking, expired };
}

// ------------------------------------------------------------------- kind

// A terminal cswap starts for itself, such as a footer dashboard: never a row.
// Set as a label when it starts (`UTILITY_LABEL` in src/herdr.rs).
export const UTILITY = "cswap.utility";
// The footer's dashboards, by the names they run under (DASHBOARDS in
// mods/cswap-chrome/dashboards.js), for those started before the label.
export const UTILITY_NAMES = new Set(["cswap-dashboard", "fastgate-dashboard"]);

// What a terminal is to this list, the one place that says so:
// - "utility": cswap's own, never listed;
// - "sleeper": an agent asleep or waking (`asleep`: the addresses the list
//   counts as asleep, sleepState's answer);
// - "agent": a program that reports a status, or that herdr knows as an agent;
// - "plain": anything else: a shell, leaf, htop, a dev server.
// A plain terminal is a row like an agent; the agent's extras (status,
// account, sleep) are what it does not have. Null for no terminal.
export function kindOf(k, { asleep = null } = {}) {
  if (!k) return null;
  if (k.labels?.[UTILITY] || UTILITY_NAMES.has(k.name)) return "utility";
  if (asleep?.has(k.address)) return "sleeper";
  if (k.program?.agent || REPORTED.has(k.status)) return "agent";
  return "plain";
}

// The terminals with a pane that agents() leaves out, as rows shaped like
// herdr's agents() (AgentInfo), so the list draws, pins, hides, drags and
// orders them as it does agents: plain terminals, and agents that have not
// reported a status yet (an older one, one inside tmux, one just started).
// `plain: true` marks them: `status` is null, and they have no time of their
// own. Their menu follows kindOf, so an agent still gets an agent's menu.
// `ps`: panes(), `sp`: spaces(), `all`: terminals(), `listed`: the addresses
// agents() has, which are never listed twice.
export function plainRows(ps, sp, all, { asleep = null, listed = null } = {}) {
  const byAddress = new Map((all ?? []).map((k) => [k.address, k]));
  const where = new Map();
  for (const s of sp ?? []) (s.tabs ?? []).forEach((tb, i) => where.set(tb.id, { s, tb, i }));
  const out = [];
  const seen = new Set(listed ? [...listed.keys()] : []);
  for (const p of ps ?? []) {
    const k = p.terminal ? byAddress.get(p.terminal) : null;
    if (k?.state !== "live" || seen.has(k.address)) continue;
    const kind = kindOf(k, { asleep });
    if (kind !== "plain" && kind !== "agent") continue;
    const at = where.get(p.tab);
    if (!at) continue;
    seen.add(k.address);
    out.push({
      address: k.address, pane: p.pane, space: at.s.id, space_name: at.s.name,
      tab: p.tab, tab_index: at.i, tab_name: at.tb.name ?? "",
      status: null, since: null, app: null, program: p.program ?? k.program ?? null,
      title: p.title ?? k.title ?? "", pane_name: p.name ?? null, seq: 0, pinned: false,
      focused: Boolean(p.focused), plain: true,
    });
  }
  return out;
}

// The menu of a plain terminal, in order. `gap`: a line above the item.
// `local`: a terminal of this computer; only those are saved and restored,
// so only they have On restore.
export function terminalItems({ canUnpin = false, local = true } = {}) {
  return [
    { id: "copy", label: "Copy terminal ID" },
    { id: "rename", label: "Rename\u2026" },
    { id: "right", label: "Show on the right", gap: true },
    { id: "below", label: "Show below" },
    { id: "hide", label: "Hide" },
    { id: "openAs", label: "Open as" },
    ...(local ? [{ id: "restore", label: "On restore" }] : []),
    { id: "end", label: "End terminal\u2026", gap: true },
    ...(canUnpin ? [{ id: "unpin", label: "Unpin" }] : []),
  ];
}

// What `terminal.kill` on `address` ends besides it: its live descendants,
// walking through finished ones. Two herdr rules end a child: the kill walks
// the whole tree but stops at a child with a pane or a herdr.space label, and
// the core ends every child with its parent unless --outlive-parent. So a
// child, and what is under it, lives on only when it was started to outlive
// its parent and has a pane or that label.
// `all`: terminals(); `paned`: the addresses that have a pane.
export function endsWith(address, all, paned = new Set()) {
  const kidsOf = new Map();
  for (const k of all ?? []) {
    if (!k.parent) continue;
    if (!kidsOf.has(k.parent)) kidsOf.set(k.parent, []);
    kidsOf.get(k.parent).push(k);
  }
  const out = [];
  const seen = new Set([address]);
  const stack = [...(kidsOf.get(address) ?? [])];
  while (stack.length) {
    const k = stack.pop();
    if (seen.has(k.address)) continue;
    seen.add(k.address);
    const shown = paned.has(k.address) || Boolean(k.labels?.["herdr.space"]);
    if (shown && k.die_with_parent === false) continue;
    if (k.state === "live") out.push(k);
    stack.push(...(kidsOf.get(k.address) ?? []));
  }
  return out;
}

// What a restore does with a plain terminal, when someone chose
// (`POLICY_LABEL` in src/herdr_plain.rs): a shell in its old folder, its
// command run again, or nothing. With no label, the default: a shell, or
// the command again for a read-only viewer such as leaf or htop.
export const RESTORE = "cswap.restore";
export const RESTORE_CHOICES = [
  { id: "default", label: "Default", note: "viewers re-run", short: "Default" },
  { id: "shell", label: "Shell in its folder", short: "Shell" },
  { id: "command", label: "Re-run its command", short: "Re-run" },
  { id: "none", label: "Don't restore", short: "Off" },
];
export const restoreChoice = (k) => {
  const v = k?.labels?.[RESTORE];
  return RESTORE_CHOICES.some((c) => c.id === v && v !== "default") ? v : "default";
};
// The label that sets `choice`; the default clears it.
export const restoreLabel = (choice) => `${RESTORE}=${choice === "default" ? "" : choice}`;
// herdr itself brings a kept terminal back after a stop, as a shell. So
// "Don't restore" turns herdr's keep off, and a choice that leaves it turns
// keep back on. The `hc` words for a change from `prev` to `next`, or null:
// keep is turned on only where "Don't restore" turned it off.
export function keepFor(prev, next) {
  if (next === "none") return ["keep", "--off"];
  return prev === "none" ? ["keep"] : null;
}
// Is `k` a plain terminal of this computer set not to come back? Only such a
// one has its keep turned off: never an agent or a sleeper that runs in a
// shell once set so (its menu has no On restore), nor another computer's.
// `asleep`: the addresses that sleep, as kindOf takes them.
export const unkept = (k, { asleep = null } = {}) =>
  kindOf(k, { asleep }) === "plain" && !machineOf(k.address) && restoreChoice(k) === "none";
// May hiding `k` keep it (`hc keep`)? Not when it is set not to come back.
export const keepsHidden = (k, opts = {}) => !unkept(k, opts);
// herdr keeps a terminal it shows in a pane, whoever shows it. So each time
// an unkept terminal is in a pane it was not in (`paneOf`: address to pane
// id; a move makes a new pane even between two renders), it needs
// `hc keep --off` again. While herdr still says it is kept on the same pane,
// that is tried again UNKEEP_GAP_MS apart, UNKEEP_TRIES times in all, never
// on every render. `seen`: the last answer's, address to { pane, tries, at }.
// `skip`: addresses with a change of choice in flight, left alone.
export const UNKEEP_TRIES = 3;
export const UNKEEP_GAP_MS = 5000;
export function unkeepShown(all, paneOf, seen = new Map(), { asleep = null, skip = null, now = Date.now() } = {}) {
  const next = new Map();
  const off = [];
  for (const k of all ?? []) {
    const pane = paneOf.get(k.address);
    if (k.state !== "live" || !pane || skip?.has(k.address) || !unkept(k, { asleep })) continue;
    const was = seen.get(k.address);
    if (!was || was.pane !== pane) {
      off.push(k.address);
      next.set(k.address, { pane, tries: 1, at: now });
    } else if (k.keep === true && was.tries < UNKEEP_TRIES && now - was.at >= UNKEEP_GAP_MS) {
      off.push(k.address);
      next.set(k.address, { pane, tries: was.tries + 1, at: now });
    } else {
      next.set(k.address, was);
    }
  }
  return { off, seen: next };
}

// What a click on a closed plain terminal's row does, for its tooltip.
// `c`: its row from `cswap herdr closed --json`.
// A command kept out of the save comes back as a shell, and says why.
export function closedPlainTip(c, ago = "") {
  const folder = (c.cwd ?? "").split("/").filter(Boolean).pop() || c.cwd || "its folder";
  const again = c.policy === "command" && c.argv?.length ? ` and run ${c.argv.join(" ")} again` : "";
  const why = c.policy === "command" && !c.argv?.length && c.refused ? ` as a shell: ${c.refused}` : "";
  return `Closed${ago ? `, last seen ${ago} ago` : ""}. Click to reopen it in ${folder}${again}${why}.`;
}

// Does ending this terminal stop something? Only a shell at its prompt, with
// nothing started from it that would end too, ends with nothing lost.
// herdr's `program` follows what runs in front (leaf inside zsh is leaf).
// `ending`: endsWith's answer.
export const endAsks = (k, ending = []) => ending.length > 0 || !(k?.program?.shell && !REPORTED.has(k?.status));

// The End terminal dialog's words. `running`: the program in front, or null
// for a shell at its prompt; `ending`: the names of what ends with it.
export function endText(address, running, ending = []) {
  const what = running ? `${address} is running ${running}.` : `${address} is a shell at its prompt.`;
  const also = ending.length === 0 ? ""
    : ending.length === 1 ? ` ${ending[0]}, started from it, ends too.`
    : ` ${ending.length} terminals started from it end too: ${ending.slice(0, 3).join(", ")}${ending.length > 3 ? "\u2026" : ""}.`;
  return `${what}${also} Ending the terminal stops ${ending.length ? "them" : "it"}. Hide keeps ${ending.length ? "them" : "it"} running instead.`;
}

// How many terminals each space lists: agents, sleepers and plain
// terminals, with a pane or hidden under the space they were last in;
// cswap's own never. Spaces where an agent reports an error are in
// `errors` (herdr's space state folds it into "blocked"). A hidden
// machine's terminals count nowhere (`away`), and a terminal counts in a
// space on its own machine only. `ags`: agents(), `ps`: panes(),
// `sp`: spaces() as shown, `all`: terminals().
export function spaceCounts({ ags, ps, sp, all, away = () => false }) {
  const count = new Map();
  const errors = new Set();
  const counted = new Set();
  const add = (sid, address) => {
    count.set(sid, (count.get(sid) ?? 0) + 1);
    counted.add(address);
  };
  for (const a of ags ?? []) if (!away(a.address)) add(a.space, a.address);
  const tabToSpace = new Map((sp ?? []).flatMap((s) => s.tabs.map((tb) => [tb.id, s.id])));
  const paneSpace = new Map();
  for (const p of ps ?? []) {
    const sid = tabToSpace.get(p.tab);
    if (p.terminal && sid) paneSpace.set(p.terminal, sid);
  }
  const listed = new Map((ags ?? []).map((a) => [a.address, a.status]));
  const live = (all ?? []).filter((k) => k.state === "live" && !away(k.address));
  const asleep = new Set(live.filter((k) => sleepState(k, { listed }).asleep).map((k) => k.address));
  for (const k of live) {
    const sid = paneSpace.get(k.address) ?? spaceByWhere(sp, k)?.id;
    if (!sid) continue;
    if (k.status === "error") errors.add(sid);
    if (counted.has(k.address) || kindOf(k, { asleep }) === "utility") continue;
    add(sid, k.address);
  }
  return { count, errors };
}

// ------------------------------------------------------------- agent kind

const AGENT_ICON = { claude: "icons/claude.svg", codex: "icons/codex.svg", agy: "icons/antigravity.svg", grok: "icons/grok.svg" };
const AGENT_TINT = { claude: true, grok: true };
// Herdr's plain agent icon, for a sleeper whose agent nobody can tell.
export const UNKNOWN_AGENT = Object.freeze({ key: "agent", icon: "icons/agent.svg", tint: true, name: null });

// The agent a sleeping terminal holds: its label, which every computer reads,
// else what this computer's cswap saw (`local`), else unknown (null).
export function agentKind(k, local = null) {
  const label = k?.labels?.[AGENT];
  return (typeof label === "string" && label.trim()) || local || null;
}

// The program a sleeper or a closed agent holds, for its icon and its name of
// last resort: a live agent of that kind (`progs`: icon path → program), else
// herdr's icon for the kind, else herdr's plain agent icon with no name.
export function heldProgram(kind, progs = null) {
  const path = AGENT_ICON[kind];
  if (!path) return UNKNOWN_AGENT;
  return progs?.get(path) ?? { key: kind, icon: path, tint: Boolean(AGENT_TINT[kind]), name: kind };
}

// ------------------------------------------------------------------- names

// A title that names the work: not the program's own name, a path, a
// user@host prompt, or the sleeper's command line.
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

// The name a list keeps for an agent: one just given on this computer (until
// its label comes back; "" when cleared), else the one on its terminal, which
// any computer's list may have set, else this computer's own record.
export function savedName(address, k, names = null, pending = null) {
  if (pending?.has(address)) return pending.get(address) || null;
  // This computer's own record first: on the terminal's owner it matches the
  // label (the owner writes both); on a viewer it is the viewer's own name for
  // it, which only the viewer sees. Then the owner's label.
  const own = names?.[address];
  if (typeof own === "string" && own.trim()) return own.trim();
  const label = k?.labels?.[NAME];
  return typeof label === "string" && label.trim() ? label.trim() : null;
}

// How long a name given here wins over its terminal's label: until the label
// says the same, the terminal ends, or this long has passed.
export const PENDING_NAME_MS = 10000;
export const pendingKept = (name, at, k, now = Date.now()) =>
  k?.state === "live" && (k.labels?.[NAME] ?? "").trim() !== name && now - at < PENDING_NAME_MS;

// A sleeping agent's conversation title, read as an awake agent's is: from
// its terminal's title, which cswap's sleeper sets to the conversation's own
// title (src/sessions/title.rs), as the agent did while awake. A sleeper an
// older cswap started leaves its command line there; then the title this
// computer's cswap read (`local`, from `cswap herdr ls`) stands in.
// `prog`: the agent it holds, whose own name is no title.
export function sleeperTitle(k, prog, local = null) {
  return tellingTitle(k?.title, prog) || tellingTitle(local, prog);
}

// A sleeping agent's row name. Its named tab, the name a list keeps, its
// pane's or terminal's name, its conversation's title (sleeperTitle), then
// the agent's kind; the address only when nothing names it.
export function sleeperName({ address, tab = null, saved = null, pane = null, terminal = null, title = null, held = null }) {
  return tab || saved || pane?.trim() || terminal?.trim() || title || held || address;
}

// --------------------------------------------------------------------- pins

// The pins this computer takes over once: its own terminals' herdr.pinned
// labels (never another computer's: those were pinned by whoever looked) and
// the list an older version kept here. Null until this computer's terminals
// are listed, so a start with nothing loaded yet takes nothing.
export function inheritedPins(all, legacy = []) {
  const live = (all ?? []).filter((k) => k.state === "live" && !machineOf(k.address));
  if (!live.length) return null;
  const out = new Set((legacy ?? []).filter((a) => typeof a === "string" && a));
  for (const k of live) if (k.labels?.[HERDR_PIN]) out.add(k.address);
  return [...out];
}

// The pins a restore carried to this computer's terminals and this list
// does not have yet: address → ms. Null when there are none.
export function carriedPins(all, pins, now = Date.now()) {
  const out = {};
  for (const k of all ?? []) {
    const at = k.labels?.[PIN_MOVED];
    if (k.state !== "live" || machineOf(k.address) || !at || pins?.[k.address] != null) continue;
    out[k.address] = Number(at) > 0 ? Number(at) : now;
  }
  return Object.keys(out).length ? out : null;
}

export function togglePin(pins, address, now = Date.now()) {
  const next = { ...pins };
  if (next[address] != null) delete next[address];
  else next[address] = now;
  return next;
}

export function splitPinned(rows, pins, addressOf = (row) => row.address) {
  const pinned = [];
  const rest = [];
  for (const row of rows) {
    (pins[addressOf(row)] != null ? pinned : rest).push(row);
  }
  return [pinned, rest];
}

// Sleep and wake replace the program in a live terminal at the same address.
// A pin ends when the terminal is finished, or missing while its computer
// lists other live terminals. The pins of an unreachable computer wait.
// Returns the pins left, or null when none goes.
export function prunedPins(pins, all) {
  const byAddress = new Map((all ?? []).map((k) => [k.address, k]));
  const listing = new Set((all ?? []).filter((k) => k.state === "live").map((k) => machineOf(k.address)));
  const left = {};
  let dropped = false;
  for (const [address, at] of Object.entries(pins ?? {})) {
    const k = byAddress.get(address);
    const gone = k ? k.state !== "live" : listing.has(machineOf(address));
    if (gone) dropped = true;
    else left[address] = at;
  }
  return dropped ? left : null;
}

// ------------------------------------------------------- labels to fix here

// What the list on a terminal's own computer writes on it, so every other
// computer reads the same: the kind of agent a sleeper holds (when cswap saw
// it and the label is missing), the end of an asleep label left on an agent
// that reports a status, and, given `names` (this computer's own record, once,
// from before names travelled), the name it keeps when the terminal has none.
// Given `pins`, each pinned terminal carries its pin and no other does.
// Only live terminals on this computer. `ls`: address → cswap's asleep row.
// Returns [{ address, labels: ["key=value", ...] }].
export function labelChores(all, { names = null, ls = null, pins = null, nowS = Math.floor(Date.now() / 1000) } = {}) {
  const out = [];
  for (const k of all ?? []) {
    if (k.state !== "live" || machineOf(k.address)) continue;
    const labels = [];
    const own = names?.[k.address];
    if (typeof own === "string" && own.trim() && !k.labels?.[NAME]) labels.push(`${NAME}=${own.trim()}`);
    const row = ls?.get(k.address);
    if (row?.agent && row.asleep && !k.labels?.[AGENT]) labels.push(`${AGENT}=${row.agent}`);
    const at = asleepSince(k);
    // Stale: herdr hears from an agent there, cswap does not see a sleeper.
    if (at != null && REPORTED.has(k.status) && !row?.asleep && nowS - at > STALE_ASLEEP_S) labels.push(`${ASLEEP}=`);
    const pin = k.labels?.[PINNED] ?? "";
    const wanted = pins?.[k.address] != null ? String(pins[k.address]) : "";
    if (pins && pin !== wanted) labels.push(`${PINNED}=${wanted}`);
    // A carried pin, once it is a pin here.
    if (pins && k.labels?.[PIN_MOVED] && pins[k.address] != null) labels.push(`${PIN_MOVED}=`);
    // `key`: the chore, with the labels it clears, so a later stale label is a new chore.
    if (labels.length) out.push({ address: k.address, labels, key: `${k.address} ${labels.join(" ")} @${at ?? ""}${pin && ` ${pin}`}` });
  }
  return out;
}

// ------------------------------------------------------------------ spacing

// One 4 px grid. A sub-agent row is the base step; an agent row is a little
// taller and has GROUP_GAP above it. A group's header is as tall as an agent
// row, so folded headers stack as a list. An open group has HEAD_GAP from its
// header to its first row and SPACE_GAP after its last row; a machine's
// heading has SPACE_GAP above it and HEAD_GAP under it.
export const SUB_H = 26;
export const ROW_H = 28;
export const GROUP_GAP = 4;
export const HEAD_GAP = 8;
export const SPACE_GAP = 16;

// The space above an item of the list: `cur` and `prev` (the item drawn just
// before it, null at the top) are "machine" (a machine's heading), "open" (a
// group with its rows) or "folded" (a group's header alone).
export function gapAbove(prev, cur) {
  if (!prev) return 0;
  if (cur === "machine") return SPACE_GAP;
  if (prev === "machine") return HEAD_GAP;
  if (prev === "open") return SPACE_GAP;
  return 0;
}

// The key a machine's fold is kept under on this computer, by machine name.
export const machineFoldKey = (name) => `machine:${name ?? ""}`;

// ---- another computer's terminals -------------------------------------------

// The space a terminal was last shown in: herdr keeps "space / tab" in its
// `where` label after its pane is gone. Only a space on the terminal's own
// machine: a same-named space elsewhere is someone else's.
export function spaceByWhere(sp, k) {
  const name = (k?.labels?.where ?? "").split(" / ")[0];
  if (!name) return null;
  const machine = machineOf(k?.address);
  return sp.find((s) => s.name === name && (s.machine ?? null) === machine) ?? null;
}

// Is this command line cswap's sleeper? (`sleeper_entry` in src/herdr_sleep.rs)
export function isSleeperArgv(argv) {
  if (!Array.isArray(argv) || argv.length < 4) return false;
  const stem = String(argv[0]).split(/[\\/]/).pop().replace(/\.[^.]*$/, "");
  return stem === "cswap" && argv[1] === "herdr" && argv[2] === "sleeper";
}

// Why a wake must not press the wake key on another computer's terminal, or
// null when it is cswap's sleeper there: `t` is `hc get <t> --json`, and its
// label and the program in front must agree.
export function remoteWakeRefusal(t) {
  if (!t || t.state !== "live") return "it is not running";
  if (!t.labels?.[ASLEEP]) return "it is not marked asleep";
  if (!isSleeperArgv(t.foreground?.argv)) return `${t.foreground?.name || "another program"} runs in it, not cswap's sleeper`;
  return null;
}

// herdr's agents(), panes() and tabs() fold an agent's "error" into
// "blocked"; terminals() keeps its own word. The agents as the list shows them.
export function withErrors(ags, all) {
  const errors = new Set((all ?? []).filter((k) => k.status === "error").map((k) => k.address));
  return errors.size ? ags.map((a) => (errors.has(a.address) && a.status !== "error" ? { ...a, status: "error" } : a)) : ags;
}

// ---- machines: hidden here, off, and the Machines panel's rows ------------

// The machines this computer hides: { name: true }, kept per viewing
// computer (shared() is this window's), keyed by machine name.
export const MACHINES_HIDDEN = "cswap.machines.hidden";

// The hidden machines' names. This computer is never hidden.
export const hiddenSet = (store) => new Set(Object.entries(store ?? {}).filter(([n, on]) => n && on).map(([n]) => n));

// What the list shows of herdr's data with `hidden` machines left out: their
// spaces, panes, agents and terminals. The shown space stays, with what runs
// in it and their sub-agents, until focus moves.
// The spaces shown with `hidden` machines left out: the shown space stays.
export const shownSpaces = (sp, hidden) => (hidden?.size ? sp.filter((s) => !hidden.has(s.machine ?? null) || s.active) : sp);

export function shownWorld(data, hidden) {
  if (!hidden?.size) return data;
  const { ags, all, ps, sp } = data;
  const away = (machine) => machine != null && hidden.has(machine);
  const spOut = shownSpaces(sp, hidden);
  const tabs = new Set(spOut.flatMap((s) => s.tabs.map((tb) => tb.id)));
  const psOut = ps.filter((p) => !away(machineOf(p.pane)) || tabs.has(p.tab));
  const kept = new Set(psOut.map((p) => p.terminal).filter(Boolean));
  // Sub-agents of what stays, however deep.
  for (let grew = true; grew;) {
    grew = false;
    for (const k of all) {
      if (!kept.has(k.address) && k.parent && kept.has(k.parent)) { kept.add(k.address); grew = true; }
    }
  }
  const shown = (address) => !away(machineOf(address)) || kept.has(address);
  return { ...data, ags: ags.filter((a) => shown(a.address)), all: all.filter((k) => shown(k.address)), ps: psOut, sp: spOut };
}

// A rename carries what this computer keeps by machine name to the new name.
export function renamedKeys(store, from, to) {
  if (!store || !(from in store) || from === to) return null;
  const { [from]: v, ...rest } = store;
  return { ...rest, [to]: v };
}

// …and what it keeps by terminal address (`from/t7` becomes `to/t7`).
export function renamedAddresses(store, from, to) {
  if (!store || from === to) return null;
  let changed = false;
  const out = {};
  for (const [k, v] of Object.entries(store)) {
    if (machineOf(k) === from) { out[`${to}${k.slice(from.length)}`] = v; changed = true; } else out[k] = v;
  }
  return changed ? out : null;
}

// The Machines panel's rows, from `cswap herdr machine ls --json` (`listed`:
// hc's machines with can_off/off_why; `off`: cswap's records) and the
// hidden set. `state` is hc's word with spaces (connected, connecting,
// needs login, unreachable) or "off".
// An off record and a machine hc keeps can share a name (one was added or
// renamed to it meanwhile): both rows show, and neither switch moves until
// one is renamed or deleted. `key` tells the two rows apart.
export function machineRows({ machines: listed = [], off = [] } = {}, hidden = new Set()) {
  const offNames = new Set(off.map((s) => s.name));
  const onNames = new Set(listed.map((m) => m.name));
  const rows = listed.map((m) => {
    const clash = offNames.has(m.name) ? `an off machine is also called ${m.name}: delete or rename one first` : null;
    return {
      key: m.name,
      name: m.name,
      state: String(m.state ?? "unknown").replace(/_/g, " "),
      detail: m.target ?? "",
      off: false,
      canSwitch: m.can_off === true && !clash,
      why: clash ?? (m.can_off === true ? null : (m.off_why ?? "cswap can't read what brings it back")),
      needsLogin: m.state === "needs_login",
      temporary: Boolean(m.temporary),
      hidden: hidden.has(m.name),
    };
  });
  for (const s of off) {
    const clash = onNames.has(s.name) ? `a machine called ${s.name} is on here: rename it first` : null;
    rows.push({
      key: `off:${s.name}`, name: s.name, state: s.claim ? "turning on" : "off", detail: s.target ?? "", off: true,
      canSwitch: !clash && !s.claim, why: clash, needsLogin: false, temporary: Boolean(s.temporary), hidden: hidden.has(s.name),
    });
  }
  return rows.sort((a, b) => a.name.localeCompare(b.name) || Number(a.off) - Number(b.off));
}

// A machine name the panel may rename to: not empty, not taken by a machine
// hc keeps or by an off record.
export function renameRefusal(to, from, { machines: listed = [], off = [] } = {}) {
  if (!to || to === from) return "same name";
  if (listed.some((m) => m.name === to)) return `a machine is called ${to} already`;
  if (off.some((s) => s.name === to)) return `an off machine is called ${to}: delete it first, or pick another name`;
  return null;
}

// …and the list's folds: the machine's own and its spaces' groups (`sp-<id>`,
// a remote space id starting `<machine>/`).
export function renamedFolds(list, from, to) {
  if (!Array.isArray(list) || from === to) return null;
  let changed = false;
  const out = list.map((id) => {
    if (typeof id !== "string") return id;
    const at = (prefix) => (id.startsWith(prefix) ? id.slice(prefix.length) : null);
    let next = null;
    if (id === machineFoldKey(from)) next = machineFoldKey(to);
    else if (id === `elsewhere-${from}`) next = `elsewhere-${to}`;
    else if (at(`sp-${from}/`) !== null) next = `sp-${to}/${at(`sp-${from}/`)}`;
    // An agent's own fold: its address.
    else if (machineOf(id) === from) next = `${to}/${at(`${from}/`)}`;
    if (next === null) return id;
    changed = true;
    return next;
  });
  return changed ? out : null;
}

// ---- state colours -----------------------------------------------------------

// Needs input is yellow: the theme's warning, else its yellow (ansi3). herdr's
// `blocked` is red in every theme, and red reads as an error. cswap-pane and
// cswap-tabs keep a copy of this line (a mod can't import from another).
export const needsColor = (t) => t.warning ?? t.ansi3 ?? t.working ?? t.dim;

// A state's colour: needs input yellow, an error red (the theme's blocked),
// the rest as the theme names them.
export const statusColor = (t, s) => (s === "blocked" ? needsColor(t) : s === "error" ? t.blocked : t[s]) ?? t.dim;

// ---- Rows at work: a switch, a restart, falling asleep

// How long a switch or a restart may take: the cswap command's own timeout.
export const SWITCH_MS = 120000;
export const SLEEP_MS = 60000;
// Past the command's timeout, its answer is lost rather than late.
export const BUSY_MARGIN_MS = 15000;
// Room for finding cswap first (three places, 10 s each) while its path is
// not known yet.
export const PROBE_MS = 30000;
// A row this far past its deadline is from before herdr restarted: it goes
// without a toast.
export const BUSY_FORGET_MS = 300000;

// The rows that read "switching…" and the like live in shared() under BUSY,
// so every window shows them and any copy of the list can settle them:
// { [address]: { word, run, at, until, what } }. Each run has its own id: a
// run ends only its own row, so a late answer never clears a newer run's
// row, and a row whose answer never comes is taken off at its deadline,
// however its work went. All pure: the caller reads and writes shared().
// The sub-agents under an agent that are in a turn (`cswap herdr info`'s
// `children_working`). They report to it by having herdr type into its
// terminal, and while it is stopped that text lands in a bare shell and is
// lost. So such an agent is asked about first, and in a selection it stays
// as it is.
export const working = (info) => info?.children_working ?? [];

// Why a selected agent stays where it is, if it does.
export const stays = (i) => i.error ?? i.why_not
  ?? (i.conversation === "unknown" ? "conversation not found" : null)
  ?? (working(i).length ? "sub-agents working" : null);

// A switch of the selected agents (`cswap herdr info` of each) to account
// `key`: the ones that can move and are not there already. When none is
// left, `why` says so: all that can move are there already, or none can.
export function selectionSwitch(infos, key) {
  const movable = (infos ?? []).filter((i) => !stays(i));
  const addresses = movable.filter((i) => i.account !== key).map((i) => i.terminal);
  if (addresses.length) return { addresses, why: null };
  const why = movable.length ? "all that can move are there already" : "none can move";
  return { addresses, why };
}

// The id of a new job in the shared store (takeJob, main.js): the time it was
// asked, which is how old it is, and always above the last one given out.
// Whoever takes a job clears it there, so the clock and the store alone could
// give the next job the same id, and it would pass for one already taken.
// `prev`: the job there now, which a copy of the mod before a reload may have
// made.
let lastId = 0;
export function nextId(prev = null) {
  lastId = Math.max(Date.now(), lastId + 1, (prev?.id ?? 0) + 1);
  return lastId;
}

export const BUSY = "cswap.busy";

export const newRun = (now = Date.now()) => `${now.toString(36)}-${Math.random().toString(36).slice(2, 8)}`;

export const busyStart = (rows, address, word, ms, now, run, what = null) =>
  ({ ...(rows ?? {}), [address]: { word, run, at: now, until: now + ms, what } });

// The rows without run `run` of `address`; null when that row is not there
// (it was settled already, or a newer run has it).
export function busyEnd(rows, address, run) {
  if (rows?.[address]?.run !== run) return null;
  const next = { ...rows };
  delete next[address];
  return next;
}

// The earliest deadline, so a timer can wake the list for it.
export function busyNext(rows) {
  let soon = null;
  for (const r of Object.values(rows ?? {})) {
    if (typeof r?.until === "number" && (soon === null || r.until < soon)) soon = r.until;
  }
  return soon;
}

// The rows past their deadline taken off: `late` to settle with a toast;
// long-forgotten or malformed ones just go.
export function busyOverdue(rows, now, forget = BUSY_FORGET_MS) {
  const rest = {};
  const late = [];
  let changed = false;
  for (const [address, r] of Object.entries(rows ?? {})) {
    if (typeof r?.until !== "number") { changed = true; continue; }
    if (now < r.until) { rest[address] = r; continue; }
    changed = true;
    if (now - r.until <= forget) late.push({ address, ...r });
  }
  return { rows: rest, late, changed };
}

// What to say about a row whose answer never came, from cswap's look at the
// agent afterwards (`cswap herdr info --json`; null when that failed too).
export function lateVerdict(late, info, now) {
  const t = late.address;
  const after = `${Math.round((now - late.at) / 1000)} s`;
  const what = late.what ?? {};
  if (what.kind === "switch" && info?.account) {
    const on = info.name ?? info.account;
    if (info.account === what.key) {
      if (info.status === "blocked") {
        return { title: `${t} runs on ${what.name} now, and waits for you`, body: `cswap's answer did not come back. Look at ${t}: it may ask which account keeps the conversation.`, level: "warning" };
      }
      return { title: `${t} runs on ${what.name} now`, body: "cswap's answer did not come back, but that is where cswap sees it running.", level: "success" };
    }
    return { title: `${t} is not on ${what.name}`, body: `No answer from cswap after ${after}. ${t} runs on ${on} now. Try again if it should move.`, level: "warning" };
  }
  const how = { switch: "moved", restart: "restarted", sleep: "asleep" }[what.kind] ?? "done";
  return { title: `${t}: ${how}?`, body: `No answer from cswap after ${after}. Look at the terminal.`, level: "warning" };
}

// The first of `items` that `works` says yes to, tried in order; throws the
// last failure (or says none worked) when there is none.
export async function firstWorking(items, works) {
  let failed = null;
  for (const item of items) {
    try {
      if (await works(item)) return item;
    } catch (e) {
      failed = e;
    }
  }
  throw failed ?? new Error("none of them worked");
}

// Runs cswap commands. Which cswap to run (by name, then where its
// installers put it: the app's PATH may lack them) is found by asking each
// for its version, and only the found path, a string, is kept: never a
// promise, which a closing copy of the mod could leave pending for good.
// A command runs once. When it fails, the path is asked again: if it still
// answers, the command itself failed or timed out and is never run again
// (a switch would stop and start the agent twice); if it is gone, the
// command never ran, so it runs once more from wherever cswap is now.
// `start(f)` runs `f`, which starts one program, and gives back its result:
// a caller passes one that starts it in a call of its own (see ownCall in
// main.js); by default it starts here and now.
const startHere = (f) => f();

// Starts `fn`, which starts one program (exec, hc), at the top of a call
// that the copy owning `cx` makes: a timer of its own. herdr ties a program
// to the call that is running when it starts, and code after an await may
// run inside another copy's call, such as a confirm dialog that is closing.
// Closing that copy cancels the program's answer and leaves it pending for
// good: a switch asked for there was lost that way, its row stuck on
// "switching…". Gives back what `fn` gives. (cswap-chrome/runs.js has the
// same, as mods cannot import from each other; the tests hold both.)
//
// `owner`, when given, is the view that owns the call. Without it herdr
// gives the timer to the view whose call is running when ownCall runs,
// which after an await may be a popup that is closing, and a closed owner
// drops the timer: the program never starts and its promise never settles.
export function ownCall(cx, fn, owner) {
  return new Promise((resolve, reject) => {
    cx.timer.after(0, () => {
      try { resolve(fn()); } catch (e) { reject(e); }
    }, owner === undefined ? undefined : { owner });
  });
}

export class CswapRunner {
  constructor(candidates, exec) {
    this.candidates = candidates;
    this.exec = exec;
    this.bin = null;
  }

  known() {
    return this.bin !== null;
  }

  async answers(bin, timeout = 10000, start = startHere) {
    try {
      return (await start(() => this.exec(bin, ["--version"], { timeout }))).code === 0;
    } catch {
      return false;
    }
  }

  async path(start = startHere) {
    if (this.bin) return this.bin;
    let bin;
    try {
      bin = await firstWorking(this.candidates(), (b) => this.answers(b, 10000, start));
    } catch (e) {
      throw new Error(`cswap not found (${String(e?.message ?? e)})`);
    }
    this.bin = bin;
    return bin;
  }

  async run(args, timeout, start = startHere) {
    const bin = await this.path(start);
    const go = (b) => start(() => this.exec(b, args, { timeout }));
    try {
      return await go(bin);
    } catch (e) {
      if (await this.answers(bin, 5000, start)) throw e;
      if (this.bin === bin) this.bin = null;
      let next;
      try { next = await this.path(start); } catch { throw e; }
      if (next === bin) throw e;
      return go(next);
    }
  }
}
