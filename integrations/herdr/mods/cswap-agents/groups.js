// How lists of agents are grouped and sorted: by space, by state and by date.
// The agents list (main.js) and the Restore dialog (restore.js) both group
// through here, so the two read the same and neither keeps a copy. Nothing
// here imports herdr: node tests load it.

// The group for what is in no space herdr has now. It goes last.
export const NO_SPACE = "No space";

// Sorted items cut into groups: neighbours for which `groupOf` gives the same
// id share one. The order is the items' own.
export function sections(items, groupOf) {
  const out = [];
  for (const item of items) {
    const g = groupOf(item);
    if (out.at(-1)?.id === g.id) out.at(-1).members.push(item);
    else out.push({ ...g, members: [item] });
  }
  return out;
}

// Items by the space they are in: `of(id)` gives a space's, in their order,
// and `none` holds the ones for which `spaceOf` gives no id.
export function bySpace(items, spaceOf) {
  const spaces = new Map();
  const none = [];
  for (const item of items) {
    const id = spaceOf(item) ?? null;
    if (id === null) { none.push(item); continue; }
    if (!spaces.has(id)) spaces.set(id, []);
    spaces.get(id).push(item);
  }
  return { of: (id) => spaces.get(id) ?? [], none };
}

// The two names in a "space / tab" place, as herdr writes it.
export function placeNames(place) {
  const [space = "", ...tab] = (place ?? "").split(" / ");
  return { space: space.trim() || null, tab: tab.join(" / ").trim() || null };
}

// The space an agent that cswap wrote down goes back to: the first of `ids`
// that is still there, else the one its `place` names. `sp`: the spaces it
// can be in, which are this computer's, as cswap writes down no other's.
export function savedSpace(sp, ids, place) {
  for (const id of ids) {
    const s = id ? sp.find((x) => x.id === id) : null;
    if (s) return s;
  }
  const { space } = placeNames(place);
  return (space && sp.find((x) => x.name === space)) || null;
}

// The date group of a moment `at` (ms), by this computer's calendar. "This
// week" is the five days before yesterday, so it does not empty on a Monday.
export function dateGroup(at, now = Date.now()) {
  const d = new Date(now);
  const daysAgo = (n) => new Date(d.getFullYear(), d.getMonth(), d.getDate() - n).getTime();
  if (at >= daysAgo(0)) return { id: "day-today", label: "Today" };
  if (at >= daysAgo(1)) return { id: "day-yesterday", label: "Yesterday" };
  if (at >= daysAgo(6)) return { id: "day-week", label: "This week" };
  return { id: "day-older", label: "Older" };
}

// A length of time in a few letters, for a narrow column: "<1m", "4m", "3h", "2d".
export function duration(ms) {
  const m = Math.floor(ms / 60000);
  if (m < 1) return "<1m";
  if (m < 60) return `${m}m`;
  const h = Math.floor(m / 60);
  return h < 24 ? `${h}h` : `${Math.floor(h / 24)}d`;
}
