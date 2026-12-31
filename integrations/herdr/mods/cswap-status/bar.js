// The bottom bar with every machine side by side: which ones, and how much room
// each one's rings get. No herdr imports: node tests load it.

// This computer first, then the others by name, as the agents list has them.
// `machines` is herdr's list, `shown` the machine on screen, there even when
// herdr does not list it, and `temps` the temporary ones, which it never lists.
export function barMachines(machines, shown = null, temps = []) {
  const names = (Array.isArray(machines) ? machines : []).map((m) => m?.name);
  return [null, ...[...new Set([...names, ...temps, shown])].filter((n) => typeof n === "string" && n).sort((a, b) => a.localeCompare(b))];
}

// The temporary machines (`hc machine add --temp`) connected now, out of `hc
// machine ls --json`. Null when it cannot be read.
export function temporaryOnes(stdout) {
  try {
    const list = JSON.parse(stdout)?.machines;
    return Array.isArray(list) ? list.filter((m) => m?.temporary === true && m.state === "connected" && typeof m.name === "string").map((m) => m.name) : null;
  } catch {
    return null;
  }
}

// `room` for parts that need `needs`: all they need when it fits. Else the small
// ones get theirs, and the rest share what is left evenly.
export function shareRoom(needs, room) {
  const out = needs.map(() => 0);
  let left = Math.max(0, room);
  const order = needs.map((_, i) => i).sort((a, b) => needs[a] - needs[b]);
  order.forEach((i, k) => {
    out[i] = Math.min(needs[i], left / (order.length - k));
    left -= out[i];
  });
  return out;
}
