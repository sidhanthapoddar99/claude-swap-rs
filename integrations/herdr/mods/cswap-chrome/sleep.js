// Which agents the footer's timer puts to sleep, and what a restore says. No
// herdr imports: node tests load it. The settings behind it are cswap's, from
// every save reply (`policy_json` in src/herdr_sleep.rs).

// The label a sleeping agent's terminal carries (cswap sets and clears it).
export const ASLEEP = "cswap.asleep";
// The pins of the agents list, `{ address: ms }`, in herdr's shared store. As
// cswap-agents/decide.js has it: mods cannot import from each other.
export const PINS = "cswap.pins";
// States in which an agent or sub-agent is busy and stays awake.
export const TURN = new Set(["working", "blocked", "error"]);

// The agents due to sleep now, longest idle first. Only agents at the top
// (no live parent) on this machine, idle or done for longer than the timer,
// not asleep, not looked at, not pinned while cswap keeps those awake, with
// no sub-agent below them in a turn, and not refused since they last did
// something. cswap checks its settings and the agent again before each sleep.
// `all`: herdr's terminals. `looked`: the addresses on screen. `lastActive`:
// address → ms. `refused`: address → the lastActive cswap refused it at.
export function dueToSleep({ all, policy, pins = {}, looked = new Set(), lastActive, refused = new Map(), now = Date.now() }) {
  const minutes = policy?.auto_sleep_minutes ?? 0;
  if (!(minutes > 0)) return [];
  const live = new Map(all.filter(k => k.state === "live").map(k => [k.address, k]));
  const since = (address) => lastActive?.get(address) ?? now;
  // A pin a restore carried counts before the agents list takes it over
  // (`PIN_MOVED` in mods/cswap-agents/decide.js).
  const pinned = (address) => policy.keep_pinned_awake !== false
    && (pins?.[address] != null || !!live.get(address)?.labels?.["cswap.pin.moved"]);
  // Walk through ended intermediaries so a live grandchild still protects its ancestor.
  const byAddr = new Map(all.map(k => [k.address, k]));
  const kept = new Set();
  for (const k of live.values()) {
    if (!TURN.has(k.status)) continue;
    const seen = new Set([k.address]);
    for (let up = k.parent, n = 0; up && n < 64; n++) {
      if (seen.has(up)) break;
      seen.add(up);
      kept.add(up);
      up = byAddr.get(up)?.parent;
    }
  }
  return [...live.values()]
    .filter(k => !k.address.includes("/") && !(k.parent && live.has(k.parent)) && k.program?.agent
      && (k.status === "idle" || k.status === "done") && !k.labels?.[ASLEEP]
      && !looked.has(k.address) && !kept.has(k.address) && !pinned(k.address)
      && now - since(k.address) > minutes * 60000
      && refused.get(k.address) !== since(k.address))
    .sort((x, y) => since(x.address) - since(y.address))
    .map(k => k.address);
}

export const count = (n, word) => `${n} ${word}${n === 1 ? "" : "s"}`;

// What the restore after a stop says, or null when there is nothing to say.
// `can_wake: false`: the agent is there asleep, and something keeps it so.
export function startupToast(rows) {
  const { back, asleep, failed: launches } = restored(rows);
  const failed = launches + rows.filter(row => row.did === "skipped" && !row.there).length;
  const stuck = rows.filter(row => row.can_wake === false).length;
  if (!back && !failed && !stuck) return null;
  const cannot = `${count(stuck, "sleeping agent")} cannot wake`;
  if (failed) return {
    title: `${count(failed, "agent")} did not come back`,
    body: `${stuck ? `${cannot}. ` : ""}Open Restore in the sidebar to see why and try again.`,
    level: "warning",
  };
  const awake = back - asleep;
  const how = !awake ? "asleep" : !asleep ? "awake" : `${awake} awake and ${asleep} asleep`;
  return {
    title: back ? `${count(back, "agent")} back, ${how}` : cannot,
    body: stuck ? `${back ? `${cannot}. ` : ""}Open Restore in the sidebar to see why.`
      : asleep ? "Click a sleeping row to wake it." : "Each agent is back in its conversation.",
    level: stuck ? "warning" : "info",
  };
}

// Is the agent of a row of `cswap herdr restore --json` back? None for no row.
export const isBack = (row) => Boolean(row && (row.there || row.did === "run" || (row.did === "typed" && row.started)));

// What became of the rows of `cswap herdr restore --json`. This and movedPins
// are the same as in cswap-agents/restore-rows.js, for the dialog's restores:
// mods cannot import from each other, and the tests hold the two equal.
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
