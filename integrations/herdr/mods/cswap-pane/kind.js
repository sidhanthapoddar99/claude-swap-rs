// Which panes ✕ hides rather than closes. No herdr imports: node tests load it.
// A mod cannot import another mod's files, so this repeats cswap-agents'
// `UTILITY` and `UTILITY_NAMES` (decide.js); a test keeps the two the same.

export const UTILITY = "cswap.utility";
export const UTILITY_NAMES = new Set(["cswap-dashboard", "fastgate-dashboard"]);

// A terminal cswap started for itself, such as a footer dashboard.
export const isUtility = (k) => Boolean(k?.labels?.[UTILITY] || UTILITY_NAMES.has(k?.name));

// Does ✕ on this pane hide it, leaving it running? Any terminal's pane, agent
// or not: a shell, a server or leaf goes on in the background and stays in the
// agents list. A mod's pane, or one of cswap's own terminals, closes.
// A finished terminal's pane closes: there is nothing left to keep running.
export const hidesOnClose = (p, k) => Boolean(p?.terminal) && k?.state === "live" && !isUtility(k);
