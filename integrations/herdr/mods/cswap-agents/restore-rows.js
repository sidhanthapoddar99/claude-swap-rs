// What the Restore dialog shows, as plain functions of cswap's answer (`cswap
// herdr restore --dry-run --json`): each row's title, its one-word state, and
// the groups. Which agents a restore starts is cswap's to say (`did`), and so
// is whether one comes back asleep (`asleep`). Nothing
// here imports herdr: node tests load it.

import { tellingTitle } from "./decide.js";
import { NO_SPACE, bySpace, dateGroup, placeNames, savedSpace, sections } from "./groups.js";

// The chosen view, in herdr's shared store, as the list keeps its own sort.
export const RESTORE_VIEW = "cswap.restore.view";
export const VIEWS = [
  { id: "date", label: "By date" },
  { id: "space", label: "By space" },
];
// The view to show: the one chosen here, else the one that matches how the
// agents list is sorted (`sort`, its "grouped" is by space).
export function viewOf(chosen, sort) {
  return VIEWS.some((v) => v.id === chosen) ? chosen : sort === "grouped" ? "space" : "date";
}

// The group that holds the agents that run already.
export const RUNNING = "restore-running";

// Would a restore start this agent?
export const canRestore = (row) => row.did === "typed" || row.did === "run";

// A row's title: its conversation's title, else its name, else the tab it was
// in when that has a name of its own, else its agent.
export function rowTitle(row) {
  const agent = row.agent_name ?? row.agent;
  const { tab } = placeNames(row.place);
  return tellingTitle(row.title, { name: agent, key: row.agent })
    || row.name?.trim()
    || (tab && !/^\d+$/.test(tab) ? tab : null)
    || agent;
}

// A folder with the home folder as ~.
export function tilde(path, home) {
  if (!path || !home) return path ?? null;
  if (path === home) return "~";
  return path.startsWith(`${home}/`) ? `~${path.slice(home.length)}` : path;
}

// What one row says, as cswap decided it: whether the agent is there already
// (`there`), whether it can wake (`can_wake`) and why it stays as it is
// (`why`) are never worked out here. `word` for its chip, `kind` for the
// chip's colour, and `why`, a line of its own for what a person must know or
// do. `tip` explains
// the word. `was`: what a restore from this dialog did with it; `busy`: one is
// starting it now; `asleep`: the dialog asks for every agent back asleep.
export function rowState(row, { was = null, busy = false, asleep = false } = {}) {
  if (busy) return { kind: "busy", word: "starting…" };
  if (was?.did === "failed") return { kind: "failed", word: "not started", why: was.why };
  if (was?.did === "typed" && !was.started) {
    return { kind: "failed", word: "check it", why: "The launch was typed, but the agent is not seen running yet: look at the terminal." };
  }
  if (was?.did === "run" || was?.did === "typed") {
    const where = was.did === "run" ? `started again as ${was.now}` : "back in its terminal";
    return { kind: "restored", word: "restored", tip: `${where}${was.asleep ? ", asleep" : ""}` };
  }
  if (canRestore(row)) {
    const how = row.did === "typed" ? "Its terminal is back at a shell: it starts there" : "Its terminal is gone: it starts in a new one";
    return { kind: "todo", word: "to restore", tip: `${how}${row.asleep ? ", asleep" : ""}.`, why: row.why ?? (asleep && row.pinned && !row.asleep ? "It comes back awake, because it is pinned." : null) };
  }
  if (row.there === "running") return { kind: "running", word: "running", tip: row.why };
  if (row.there === "asleep" && row.can_wake === false) return { kind: "skipped", word: "can't wake", why: row.why };
  if (row.there === "asleep") return { kind: "asleep", word: "asleep", tip: "Click its row in the agents list to wake it." };
  return { kind: row.did === "failed" ? "failed" : "skipped", word: "can't restore", why: row.why };
}

// The answer of a `cswap herdr restore --json`, dry run or not. A cswap that
// failed before it had one says why on stderr instead.
export function readAnswer(out) {
  const said = String(out.stderr ?? "").replace(/^\s*(cswap: )?(error: )?/i, "").trim();
  let answer = null;
  try { answer = JSON.parse(out.stdout); } catch { /* said below */ }
  if (!Array.isArray(answer?.terminals)) throw new Error(said || "cswap did not answer");
  return answer;
}

// What restores from this dialog did with the row of a newer plan, or
// undefined. `done`: their rows, the newest first. An agent whose terminal
// was gone is in the save under its new one (`now`) after that. Another
// conversation may have the old address by then, and is not it.
export function outcomeOf(done, row) {
  return done.find((d) => (d.terminal === row.terminal || d.now === row.terminal)
    && (!d.session || !row.session || d.session === row.session));
}

// What is being restored now: a terminal, "all", or null. `run` is what
// cswap.restore.run holds. `alive(id)`: this app's list is at work on it. A
// run the app did not live to end, or that no list took in time, is over.
export function workingOn(run, alive, now = Date.now()) {
  if (!run || run.done || !(now < run.until)) return null;
  return run.taken && !alive(run.id) ? null : run.only ?? "all";
}

// What a restore from this dialog says when it is over. The dialog may be
// closed by then.
export function restoreToast(rows) {
  const { back, asleep, failed } = restored(rows);
  const agents = (n) => `${n} agent${n === 1 ? "" : "s"}`;
  if (failed) {
    return { title: `${agents(failed)} did not start`, level: "error",
      body: "The Restore list says why. Copy command there gives the line to start one by hand." };
  }
  const blocked = rows.filter((row) => row.did === "skipped" && !row.there).length;
  const left = blocked ? `${agents(blocked)} can't be restored: the Restore list says why.` : "";
  if (!back) {
    return { title: blocked ? "Nothing restored" : "Nothing to restore", level: blocked ? "warning" : "info",
      body: left || "Every agent is there already." };
  }
  const how = !asleep ? "Each is back in its conversation, idle."
    : asleep === back ? "Each is back asleep. Click its row to wake it in its conversation."
    : `${asleep} asleep, ${back - asleep} running. Click a sleeping row to wake it in its conversation.`;
  return { title: `${agents(back)} restored`, level: "info", body: [how, left].filter(Boolean).join(" ") };
}

// Does the dialog still show that the restore after a stop of herdr failed?
// While its save has agents to restore. It is not tied to the save's time:
// the attempts before the one that failed may have written a newer save.
export const startupShown = (startup, { previous, todo }) => Boolean(startup?.message) && !previous && todo > 0;

// What became of the rows of `cswap herdr restore --json`. This and movedPins
// are the same as in cswap-chrome/sleep.js, whose own restore runs after a
// stop: mods cannot import from each other, and the tests hold the two equal.
export function restored(rows) {
  const back = rows.filter(row => row.did === "run" || (row.did === "typed" && row.started));
  return {
    back: back.length,
    asleep: back.filter(row => row.asleep).length,
    failed: rows.filter(row => row.did === "failed" || (row.did === "typed" && !row.started)).length,
  };
}

// The pins with each pinned agent that came back in a new terminal pinned
// there too, so the timer still leaves it awake. Null when nothing changes.
export function movedPins(pins, rows, now = Date.now()) {
  const moved = rows.filter(row => row.pinned && row.did === "run" && row.now && pins?.[row.now] == null);
  if (!moved.length) return null;
  return { ...pins, ...Object.fromEntries(moved.map(row => [row.now, pins?.[row.terminal] ?? now])) };
}

// The rows in groups, newest first in each, the ones to restore on top.
// "date": Today, Yesterday, This week, Older, by when the agent was last
// active, else when it was saved. "space": the spaces in the list's order,
// then No space. The agents that run already need nothing, so they leave
// those groups for one of their own at the end, which starts folded.
// `stateOf(row)` is its rowState; `sp` the spaces of this computer.
export function restoreGroups(rows, { view, sp = [], savedAt = 0, stateOf = rowState, now = Date.now() }) {
  const all = rows
    .map((row) => ({
      row,
      state: stateOf(row),
      at: (row.active_at ?? savedAt) * 1000,
      space: savedSpace(sp, [row.space], row.place),
    }))
    .sort((a, b) => b.at - a.at);
  const isRunning = (e) => e.state.kind === "running";
  const rest = all.filter((e) => !isRunning(e));
  let groups;
  if (view === "space") {
    const placed = bySpace(rest, (e) => e.space?.id);
    groups = [
      ...sp.map((s) => ({ id: `sp-${s.id}`, label: s.name, members: placed.of(s.id) })),
      { id: "elsewhere", label: NO_SPACE, members: placed.none },
    ];
  } else {
    groups = sections(rest, (e) => dateGroup(e.at, now));
  }
  groups.push({ id: RUNNING, label: "Running", members: all.filter(isRunning) });
  const todo = (e) => canRestore(e.row);
  return groups.filter((g) => g.members.length).map((g) => ({
    ...g,
    todo: g.members.filter(todo).length,
    members: [...g.members.filter(todo), ...g.members.filter((e) => !todo(e))],
  }));
}
