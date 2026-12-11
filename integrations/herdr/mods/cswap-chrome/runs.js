// How the footer runs its work. No herdr imports: node tests load it.

// Starts `fn`, which starts one program (exec, hc), at the top of a call
// that the copy owning `cx` makes: a timer of its own. herdr ties a program
// to the call that is running when it starts, and code after an await may
// run inside another copy's call, such as the restore dialog. Closing that
// copy cancels the program's answer and leaves it pending for good. Gives
// back what `fn` gives. The same as cswap-agents/decide.js ownCall, as mods
// cannot import from each other; the tests hold both.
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

// Work in flight, by name, each with a deadline: work whose answer never
// comes frees its name at the deadline, and a late end never frees a newer
// run's.
export class Busy {
  constructor() {
    this.runs = new Map();
  }

  // A new run of `key` for at most `ms`, or null while one is in flight.
  start(key, ms, now = Date.now()) {
    if (this.has(key, now)) return null;
    const run = { until: now + ms };
    this.runs.set(key, run);
    return run;
  }

  end(key, run) {
    if (this.runs.get(key) === run) this.runs.delete(key);
  }

  has(key, now = Date.now()) {
    return (this.runs.get(key)?.until ?? 0) > now;
  }
}
