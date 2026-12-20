import { View, div, image, svg } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import { theme, run, props, window, shared, setShared, updates, layout, terminals, agents, panes, spaces, machines, focused, checking, hc, exec, home, openOverlay, closeOverlay, notify, nextCommand } from "herdr";
import { DASHBOARDS, HC_MS, addressOf, fastgateRow, footerHeight, hcError } from "./dashboards.js";
import { Cswaps, machineOf, machineOnScreen } from "./machine.js";
import { ownCall, Busy, countTries, dueRows, elsewhere, plainDue, plainToast, restoreWithRetries, triedOut } from "./runs.js";
import { PINS, TURN, count, dueToSleep, isBack, movedPins, restored, startupToast } from "./sleep.js";

// The sidebar's chrome with more rows in the footer: cswap and fastgate, which
// open a dashboard in a terminal over the window (dashboards.js), and Spaces
// and Machines, which ask the agents list for a popup. Closing cswap's
// dashboard ends it, so nothing keeps fetching usage in the background.
// The dashboards follow the shown space's machine, as the bottom bar does:
// on another machine they run there, and fastgate's row shows when that
// machine's cswap says fastgate is installed there.

// cswap's herdr settings, from every save reply: { auto_sleep_minutes,
// keep_pinned_awake, restore_asleep, label, fastgate }. Kept in shared for
// other mods, and so that the footer is right from its first look.
const POLICY = "cswap.sleep.policy";
// Why the restore after a stop failed, `{ message, at }`: the Restore dialog
// shows it while agents are left to restore, and clears it after that.
const STARTUP_ERROR = "cswap.restore.error";

// How long another machine's `cswap herdr sleep-policy --json` may take.
const POLICY_MS = 20000;
// A machine switched to is asked again, unless it was asked this recently.
const FRESH_MS = 15000;

// How a program starts: in a call of cx's copy (ownCall), owned by the view
// `owner`, when there is a cx; here and now otherwise.
const starter = (cx, owner) => (cx ? (f) => ownCall(cx, f, owner) : (f) => f());

// How often each agent that waits was tried (countTries in runs.js). Kept, so
// a reload or a restart of the app does not start the tries again.
function readTries() {
  try { return JSON.parse(localStorage.getItem("restoreTries") ?? "{}") ?? {}; } catch { return {}; }
}

// Room for finding cswap (three places, 10 s each, FIND_MS) and for an answer that
// is late rather than lost, on top of a command's own timeout.
const PROBE_MS = 30000;
const MARGIN_MS = 15000;

// How long ago, in a few letters: "now", "4 min", "3 h", "2 d".
function ago(seconds) {
  if (seconds < 90) return "just now";
  if (seconds < 5400) return `${Math.round(seconds / 60)} min ago`;
  if (seconds < 172800) return `${Math.round(seconds / 3600)} h ago`;
  return `${Math.floor(seconds / 86400)} d ago`;
}

function find(node, id) {
  if (node?.id === id) return node;
  for (const child of node?.children ?? []) {
    const found = find(child, id);
    if (found) return found;
  }
  return null;
}

// The sidebar's rail goes by its width, not a flag: dragging its edge narrows it too.
const narrow = () => (find(layout(), "sidebar")?.size?.px ?? Infinity) < 160;

// To the rail (on macOS wide enough for the traffic lights), or back to the width it had.
function toggleSidebar() {
  const width = find(layout(), "sidebar")?.size?.px;
  if (!narrow()) setShared("sidebar.width", width);
  // Mods edited before the rail went by width still read the flag.
  setShared("sidebar.collapsed", !narrow());
  run("layout.resize", { id: "sidebar", px: narrow() ? (shared("sidebar.width") ?? 268) : window()?.platform === "macos" ? 76 : 44 });
}

export default class WorkspaceChrome extends View {
  // Keys can open the dashboards and the restore dialog too: "<keys>":
  // "cswap-chrome.dashboard", ".fastgate" or ".restore" in keys.json.
  init(_props, cx) {
    if (!props()?.footer) return;
    // Which agent runs where is written down for `cswap herdr restore`.
    // cswap is asked every minute and writes when a save is due: the time
    // between saves is its own setting.
    // While the window is not on screen the agents still run and change, so
    // saving goes on, but cswap is asked every 10 minutes instead of every one.
    // The PATH check can restart the core. Read the save after it finishes.
    this.checkPath(cx, true);
    this.hiddenMinutes = 0;
    cx.timer.every(60000, (cx) => {
      if (window()?.visible === false && ++this.hiddenMinutes % 10) return;
      if (window()?.visible !== false) this.hiddenMinutes = 0;
      this.checkSave(cx, false);
      if (window()?.visible !== false) this.readPolicy(cx, machineOnScreen(spaces()));
    });
    this.startPathTimer(cx);
    cx.spawn(async cx => {
      for (;;) {
        const command = await nextCommand();
        if (command === "dashboard") this.openDashboard(cx, "cswap");
        else if (command === "fastgate") this.openDashboard(cx, "fastgate");
        else if (command === "restore") this.openRestore();
        cx.notify();
      }
    });
  }
  // The PATH check every ten minutes, stopped while the window is not on
  // screen. render starts it again, and checks at once if one was missed.
  startPathTimer(cx) {
    if (this.pathTimer || window()?.visible === false) return;
    if (this.pathMissed) { this.pathMissed = false; this.checkPath(cx); }
    this.pathTimer = cx.timer.every(600000, (cx) => {
      if (window()?.visible === false) { this.pathTimer?.cancel(); this.pathTimer = null; this.pathMissed = true; return; }
      this.checkPath(cx);
    });
  }
  // cswap on each machine (machine.js): found once, every call time-limited.
  cswaps() {
    return (this.found ??= new Cswaps(exec, home(), (m) => (Array.isArray(machines()) ? machines() : []).some((x) => x?.name === m && x.layout === "unavailable")));
  }
  // A cswap command on this computer. The footer passes its own cx, so its
  // commands never belong to the restore dialog's calls.
  async cswap(args, timeout = 30000, cx = null) {
    const start = starter(cx, this);
    this.bin ??= await this.cswaps().bin(null, start);
    return start(() => exec(this.bin, args, { timeout }));
  }
  // Another machine's cswap settings for herdr (as POLICY is here), for its
  // fastgate row: read when it is shown (unless it was asked under FRESH_MS
  // ago, `fresh`), then once a minute while it is. A failed read keeps the
  // last; a cswap that says nothing of fastgate gets no row.
  readPolicy(cx, machine, fresh = 0) {
    if (machine == null || checking()) return;
    if (fresh && Date.now() - (this.policyAt?.get(machine) ?? -Infinity) < fresh) return;
    cx.spawn(async (cx) => {
      try { await this.policyOf(machine, cx); } catch { /* the row stays as it was */ }
      cx.notify();
    });
  }
  // One read of a machine's settings at a time: a caller that needs them,
  // such as a key for fastgate, waits for the read under way. It resolves
  // with the settings, null when that cswap says nothing of them, and
  // rejects with why when none were ever read there.
  policyOf(machine, cx) {
    this.policies ??= new Map();
    this.policyReads ??= new Map();
    this.policyAt ??= new Map();
    if (this.policyReads.has(machine)) return this.policyReads.get(machine);
    this.policyAt.set(machine, Date.now());
    const read = (async () => {
      try {
        const r = await this.cswaps().run(machine, ["herdr", "sleep-policy", "--json"], POLICY_MS, starter(cx, this));
        let policy = null;
        try { policy = r.code === 0 ? JSON.parse(r.stdout) : null; } catch { /* too old: no row */ }
        this.policies.set(machine, policy);
      } catch (error) {
        if (!this.policies.has(machine)) throw error;
      } finally {
        this.policyReads.delete(machine);
      }
      return this.policies.get(machine);
    })();
    this.policyReads.set(machine, read);
    return read;
  }
  // The footer's work in flight: the PATH check, a save, auto-sleep, the
  // dashboard opening.
  busy() {
    return (this.runs ??= new Busy());
  }
  // herdr keeps the PATH it started with. Without cswap's shims on it, an
  // agent started by its bare name runs on its own login. cswap puts that
  // right when its setting allows: it restarts herdr's core, and the programs
  // keep running. Each outcome is said once.
  checkPath(cx, startup = false) {
    // A ten-minute path tick can coincide with every tenth save.
    if (this.busy().has("save") || this.busy().has("restore")) {
      this.pathDue = true;
      return;
    }
    this.pathDue = false;
    const run = this.busy().start("path", PROBE_MS + 60000 + MARGIN_MS);
    if (!run) return;
    cx.spawn(async (cx) => {
      try { await this.pathCheck(cx); } finally {
        this.busy().end("path", run);
        if (startup) this.checkSave(cx, false);
      }
    });
  }
  // Ask cswap whether herdr starts agents through it, and say so once.
  async pathCheck(cx) {
    let said = null;
    try {
      const r = await this.cswap(["herdr", "path", "--auto", "--json"], 60000, cx);
      if (!r.stdout.trim()) throw new Error(r.stderr.trim() || "cswap did not answer");
      const p = JSON.parse(r.stdout);
      if (p.state === "skips") {
        said = {
          title: `herdr skips cswap for ${p.skips.map(s => s.bin).join(", ")}`,
          body: p.gave_up
            ? "An agent herdr starts runs on its own login. cswap restarted herdr's core and that did not help, so it does not try again by itself. Run: cswap herdr path --fix"
            : "An agent herdr starts runs on its own login. Fix it in cswap, under Integrations, or run: cswap herdr path --fix. cswap does it by itself with \"herdr keeps to cswap\" on in its settings.",
          level: "error",
        };
      } else if (p.fixed) {
        said = {
          title: "herdr starts agents through cswap again",
          body: "herdr's core had started without cswap's shims on its PATH, so cswap restarted it. Running agents kept running.",
          level: "success",
        };
      }
    } catch (e) {
      said = { title: "cswap could not check how herdr starts agents", body: String(e?.message ?? e), level: "error" };
    }
    const key = said && said.title + said.body;
    if (said && key !== this.pathSaid) notify(said);
    // A fix is news every time; a complaint is not, until it has gone away.
    this.pathSaid = said?.level === "error" ? key : null;
  }
  // Ask cswap to save: when one is due, or now when the button asks.
  checkSave(cx, byHand) {
    if (this.busy().has("path") || this.busy().has("restore")) {
      if (byHand) notify({ title: "Save is busy", body: "Wait for startup to finish, then try again." });
      return;
    }
    const run = this.busy().start("save", PROBE_MS + 30000 + MARGIN_MS);
    if (!run) return;
    cx.spawn(async cx => {
      try {
        const r = await this.cswap(["herdr", "save", ...(byHand ? [] : ["--auto"]), "--json"], 30000, cx);
        if (r.code !== 0) throw new Error(r.stderr || "cswap could not save");
        this.saved = JSON.parse(r.stdout);
        this.saveError = null;
        const policy = this.saved.sleep;
        if (policy && !checking() && JSON.stringify(shared(POLICY) ?? null) !== JSON.stringify(policy)) setShared(POLICY, policy);
        if (byHand) notify({ title: `Saved ${count(this.saved.agents - (this.saved.waiting ?? 0), "agent")}`, body: "cswap herdr restore brings them back after a stop." });
        else this.afterSave(cx);
      } catch (error) {
        this.saveError = String(error?.message ?? error).trim().split("\n")[0];
        if (byHand) notify({ title: "Not saved", body: this.saveError, level: "error" });
      } finally {
        this.busy().end("save", run);
        if (this.pathDue) this.checkPath(cx);
      }
      cx.notify();
    });
  }
  // ------------------------------------------------------------------ sleep
  // What a save reply asks of the sleep side. After a herdr stop, with
  // "herdr restores asleep" on, the agents that wait come back asleep. Otherwise,
  // with auto-sleep on, agents idle for longer than its timer fall asleep.
  // Never while `herdr-app check` loads the mod: that runs init for real.
  afterSave(cx) {
    const s = this.saved;
    const p = s?.sleep;
    if (!p || checking()) return;
    if (!s.plain_waiting) this.plainTries = null;
    // cswap's login service restores after this start of herdr: leave it be.
    const plainDue = s.plain_waiting > 0 && !elsewhere(s.restore_by);
    if (!(p.auto_sleep_minutes > 0)) {
      if (plainDue) this.restorePlain(cx);
      return;
    }
    // The agents' restore brings the plain terminals back with them.
    if (s.waiting && p.restore_asleep && !elsewhere(s.restore_by) && this.restoreAsleep(cx)) return;
    if (plainDue && this.restorePlain(cx)) return;
    this.autoSleep(cx, p);
  }
  // Bring back the plain terminals that wait after a stop of herdr, alone:
  // no agent waits, or "herdr restores asleep" is off. A save follows, and
  // says whether any still waits, such as a kept one herdr was still
  // bringing back: that one is tried again PLAIN_GAP_MS later at the
  // soonest, PLAIN_TRIES times at most. A try counts only when this window
  // made it, not when the login service has the restore.
  restorePlain(cx) {
    if (!plainDue(this.plainTries, Date.now())) return false;
    const run = this.busy().start("restore", PROBE_MS + 600000 + MARGIN_MS);
    if (!run) return true;
    cx.spawn(async cx => {
      let tried = false;
      try {
        const r = await this.cswap(["herdr", "restore", "--plain", "--claim", "window", "--json"], 600000, cx);
        if (!r.stdout.trim()) throw new Error(r.stderr.trim() || "cswap did not answer");
        const reply = JSON.parse(r.stdout);
        if (!elsewhere(reply.claimed_by)) {
          tried = true;
          const said = plainToast(reply.plain ?? []);
          if (said) notify(said);
        }
      } catch (error) {
        tried = true;
        notify({ title: "Terminals not restored", body: String(error?.message ?? error).trim().split("\n")[0], level: "error" });
      } finally {
        this.busy().end("restore", run);
        if (tried) this.plainTries = { n: (this.plainTries?.n ?? 0) + 1, at: Date.now() };
      }
      if (tried) this.checkSave(cx, false);
      cx.notify();
    });
    return true;
  }
  // Restore the agents that wait and are due for a try (dueRows): only those,
  // so an agent closed since the last save stays closed. False when none is.
  // The in-flight guard is local, and a try counts when it ends: a reload
  // during startup must be able to finish the job.
  restoreAsleep(cx) {
    const rows = this.saved.terminals ?? [];
    const tries = readTries();
    const due = dueRows(rows, tries);
    if (!due.length) return false;
    const run = this.busy().start("restore", 3 * (PROBE_MS + 600000 + MARGIN_MS) + 10000);
    if (!run) return true;
    // What the attempts so far did, for when a later one fails.
    const soFar = new Map();
    // The plain terminals the same calls brought back, by key.
    const plainSoFar = new Map();
    cx.spawn(async cx => {
      let message = null;
      // Who restores instead, when cswap says this window does not.
      let gaveWay = null;
      try {
        await restoreWithRetries(async only => {
          const r = await this.cswap(["herdr", "restore", ...only, "--asleep", "--claim", "window", "--json"], 600000, cx);
          if (!r.stdout.trim()) throw new Error(r.stderr.trim() || "cswap did not answer");
          const reply = JSON.parse(r.stdout);
          if (elsewhere(reply.claimed_by)) {
            gaveWay = reply.claimed_by;
            return [];
          }
          for (const row of reply.plain ?? []) plainSoFar.set(row.key, row);
          const rows = reply.terminals;
          // A later retry can fail or the view can close before it ends.
          // Transfer the pins from each successful batch immediately.
          if (Array.isArray(rows)) {
            this.carryPins(rows);
            for (const row of rows) soFar.set(row.terminal, row);
          }
          return rows;
        }, ms => new Promise(resolve => cx.timer.after(ms, () => resolve(), { owner: this })), due.map(row => row.terminal));
      } catch (error) {
        message = String(error?.message ?? error).trim().split("\n")[0];
      } finally {
        this.busy().end("restore", run);
        // Nothing was tried here: no try counts, and there is nothing to say.
        if (!gaveWay) {
          const now = countTries(rows, tries, due);
          localStorage.setItem("restoreTries", JSON.stringify(now));
          this.sayRestored(due, soFar, message, now);
          const said = plainToast([...plainSoFar.values()]);
          if (said) notify(said);
        }
      }
      this.checkSave(cx, false);
    });
    return true;
  }
  // What a try came to: the line in the Restore dialog while an agent is not
  // back, and a toast for those that are, and for those not tried again.
  sayRestored(due, soFar, message, tries) {
    const missing = due.filter(row => !isBack(soFar.get(row.terminal)));
    const left = missing.filter(row => triedOut(row, tries));
    const why = message ?? `${count(missing.length, "agent")} did not come back`;
    if (missing.length) setShared(STARTUP_ERROR, { message: why, at: Date.now() });
    // One given up on before keeps its line.
    else if (due.length >= (this.saved?.waiting ?? 0)) setShared(STARTUP_ERROR, null);
    const settled = [...soFar.values()].filter(row => isBack(row) || left.some(l => l.terminal === row.terminal));
    const { back } = restored(settled);
    if (message && (back || left.length)) {
      notify({ title: back ? `${count(back, "agent")} back, the rest not restored` : "Agents not restored", body: message, level: "error" });
    } else if (!message) {
      const said = startupToast(settled);
      if (said) notify(said);
    }
  }
  // Keep an agent pinned when a restore gave it a new terminal.
  carryPins(rows) {
    const pins = movedPins(shared(PINS) ?? {}, rows);
    if (pins) setShared(PINS, pins);
  }
  // Put to sleep, one at a time, each agent that has been idle or done for
  // longer than the timer. Each sleep takes 1 to 3 seconds, so the list is
  // checked again before each one. cswap refuses what it must (a turn,
  // helpers at work, an unknown conversation, and with --auto what its
  // settings keep awake); a refusal is skipped quietly and not tried again
  // until that agent's state changes.
  autoSleep(cx, policy) {
    if (this.busy().has("sleep")) return;
    const due = this.sleepy(policy);
    if (!due.length) return;
    const run = this.busy().start("sleep", PROBE_MS + due.length * 60000 + MARGIN_MS);
    if (!run) return;
    cx.spawn(async cx => {
      try {
        for (const address of due) {
          if (!this.sleepy(policy).includes(address)) continue;
          const stamp = this.idleSince(address);
          try {
            const r = await this.cswap(["herdr", "sleep", address, "--auto", "--json"], 60000, cx);
            if (r.code !== 0) { this.refused.set(address, stamp); continue; }
            const done = JSON.parse(r.stdout);
            if (!done.asleep) notify({ title: `${address} stopped, but did not fall asleep`, body: `Start it by hand: ${done.manual}`, level: "warning" });
          } catch {
            // cswap did not start: nothing else will either.
            break;
          }
        }
      } finally {
        this.busy().end("sleep", run);
      }
      cx.notify();
    });
  }
  // Update each live terminal's last-active timestamp in memory: focused,
  // shown on screen (including docked side peeks, which are real panes in the
  // active tab), working/blocked/error, or viewed (status/turn transition).
  noteActivity() {
    const now = Date.now();
    const all = terminals();
    const live = new Map(all.filter(k => k.state === "live").map(k => [k.address, k]));
    const sinceByAddr = new Map(agents().map(a => [a.address, a.since]));
    const f = focused();
    const looked = new Set([f?.terminal, f?.agent, f?.shown].filter(Boolean));
    const tab = spaces().find(s => s.active)?.tabs.find(tb => tb.active)?.id;
    for (const p of panes()) if (p.terminal && p.tab === tab) looked.add(p.terminal);
    this.lastActive ??= new Map();
    this.prevState ??= new Map();
    this.refused ??= new Map();
    for (const [address, k] of live) {
      const prev = this.prevState.get(address);
      const activeNow = looked.has(address) || TURN.has(k.status);
      if (!prev) {
        const initAt = activeNow ? now : (typeof sinceByAddr.get(address) === "number" ? sinceByAddr.get(address) : now);
        this.lastActive.set(address, initAt);
      } else if (activeNow || prev.s !== k.status || (k.turn != null && prev.turn != null && k.turn !== prev.turn)) {
        this.lastActive.set(address, now);
      }
      this.prevState.set(address, { s: k.status, turn: k.turn ?? null });
    }
    for (const address of [...this.lastActive.keys()]) {
      if (!live.has(address)) {
        this.lastActive.delete(address);
        this.prevState.delete(address);
        this.refused.delete(address);
      }
    }
    return { now, all, looked };
  }
  // The agents due to sleep now, longest idle first (dueToSleep, sleep.js).
  sleepy(policy) {
    const { now, all, looked } = this.noteActivity();
    return dueToSleep({ all, policy, pins: shared(PINS), looked, lastActive: this.lastActive, refused: this.refused, now });
  }
  // When an agent was last active (focused, shown, working, or viewed).
  idleSince(address) {
    return this.lastActive?.get(address) ?? Date.now();
  }
  // The dialog is drawn by cswap-agents (restore.js): it groups its rows as the
  // agents list does, and a mod cannot import from another.
  openRestore() {
    openOverlay({ mod: "cswap-agents", kind: "dialog", modal: true, width: 760, height: 560, props: { restore: true } });
  }
  // The row over the footer's line: when the agents were last written down,
  // a button to do it now, and the way to the restore dialog.
  saveRow(t, collapsed) {
    const s = this.saved;
    const pending = Boolean(s?.waiting);
    // The clock moves between two answers of cswap.
    const age = s?.saved_at == null ? null : ago(Math.max(0, Math.round(Date.now() / 1000) - s.saved_at));
    const text = this.saveError ? "save: cswap failed"
      : !s ? "\u2026"
      : pending ? `herdr was stopped \u00b7 ${count(s.waiting, "agent")} to restore`
      : age == null ? "nothing saved yet"
      : `saved ${age} \u00b7 ${count(s.agents, "agent")}`;
    const note = this.saveError ? this.saveError
      : pending ? `These agents ran before herdr was stopped and are not back yet. Restore brings them back, or takes them off the list. What runs now is saved beside them${age == null ? "" : `, last ${age}`}.`
      : !s ? ""
      : (s.every_minutes ? `cswap saves every ${s.every_minutes} min, which you can change in its settings.`
        : "Automatic saving is off in cswap's settings.")
        + (s.sleep?.auto_sleep_minutes > 0 ? ` Agents idle for ${s.sleep.auto_sleep_minutes} min fall asleep${s.sleep.keep_pinned_awake ? ", pinned ones excepted" : ""}.` : "");
    const button = (id, label, action) => div().id(id).flex_none().h(20).px(7).flex().items_center().rounded(5)
      .border_1().border_color(t.border).text_size(11).text_color(t.muted).cursor_pointer()
      .hover(el => el.bg(t.hover).text_color(t.foreground)).on_click(action).child(label);
    if (collapsed) {
      return div().id("cswap-saved").h(32).w(32).flex().flex_none().items_center().justify_center().rounded(8).cursor_pointer()
        .text_color(pending ? t.accent : t.dim).hover(el => el.bg(t.hover).text_color(t.foreground))
        .tooltip(`${text}. Click to restore.`).on_click(() => this.openRestore()).child("\u21ba");
    }
    return h_flex().id("cswap-saved").h(32).flex_none().px(16).gap(6).items_center().text_size(11.5)
      .child(div().id("cswap-saved-text").flex_1().min_w(0).truncate().text_color(pending ? t.accent : t.dim)
        .when(Boolean(note), el => el.tooltip(note)).child(text))
      .child(button("cswap-save-now", this.busy().has("save") ? "\u2026" : "Save", (_e, cx) => this.checkSave(cx, true)))
      .child(button("cswap-restore", "Restore", () => this.openRestore()));
  }
  // Where a dashboard's program is on `machine` (null: here): cswap found
  // once, as the save and PATH checks find it, and fastgate where that
  // machine's cswap found it, asked first when it was not asked yet.
  async program(of, machine, cx) {
    if (of === "cswap") return machine == null ? (this.bin ??= await this.cswaps().bin(null, starter(cx, this))) : this.cswaps().bin(machine, starter(cx, this));
    if (machine == null) return shared(POLICY)?.fastgate?.path ?? null;
    const policy = this.policies?.has(machine) ? this.policies.get(machine) : await this.policyOf(machine, cx);
    return policy?.fastgate?.path ?? null;
  }
  // Start a dashboard with `hc run`, within HC_MS: herdr's hc() has no time
  // limit of its own. One that answers late is ended when it does, since
  // nobody waits for it any more. Its address, or a plain line on why not.
  async startDashboard(cx, machine, { name, title, args }, bin) {
    // There, it starts in that machine's home; here, in this one's.
    const on = machine == null ? [] : ["--on", machine];
    const cwd = machine == null ? ["--cwd", home()] : [];
    const call = ownCall(cx, () => hc(["run", ...on, "--bg", "--json", "--no-parent", "--no-notify", "--rm", "--name", name, "--label", "cswap.utility=1", ...cwd, "--", bin, ...args]), this);
    const r = await Promise.race([call, cx.sleep(HC_MS).then(() => null)]);
    if (r === null) {
      call.then((late) => { const terminal = late?.code === 0 ? addressOf(late.stdout, machine) : null; if (terminal) run("terminal.kill", { terminal }); }, () => {});
      throw new Error(machine == null ? `hc did not answer in ${HC_MS / 1000} s` : `no answer from ${machine} in ${HC_MS / 1000} s`);
    }
    if (r.code !== 0) throw new Error(hcError(r.stderr, machine, this.cswaps().offline) ?? `could not start ${title}`);
    const terminal = addressOf(r.stdout, machine);
    if (!terminal) throw new Error(`could not start ${title}`);
    return terminal;
  }
  // A dashboard in a hidden terminal of its own, labelled as cswap's own so
  // the agents list leaves it out (`UTILITY` in mods/cswap-agents/decide.js),
  // shown as a dialog: a bar with
  // a close button over the terminal. One that is still running is shown again
  // instead of starting a second, and only one is open at a time. It runs on
  // the shown space's machine: there, its address is `machine/t7`. Each
  // machine has its own lock, so a stalled one never holds up another's or
  // this computer's. A switch to another machine meanwhile makes it
  // obsolete: nothing is opened over the new space, and a terminal started
  // for it is ended (one that was reused keeps running).
  openDashboard(cx, of) {
    const { name, title } = DASHBOARDS[of];
    const machine = machineOnScreen(spaces());
    const lock = `dashboard:${machine ?? ""}`;
    const job = this.busy().start(lock, PROBE_MS + 30000 + MARGIN_MS);
    if (!job) return;
    const shown = () => machineOnScreen(spaces()) === machine;
    cx.spawn(async cx => {
      try {
        let terminal = terminals().find(t => t.name === name && t.state === "live" && machineOf(t.address) === machine)?.address;
        let started = false;
        if (!terminal) {
          const bin = await this.program(of, machine, cx);
          if (!bin) throw new Error(machine == null ? `${title} is not installed` : `${title} is not installed on ${machine}`);
          if (!shown()) return;
          terminal = await this.startDashboard(cx, machine, DASHBOARDS[of], bin);
          started = true;
        }
        if (!shown()) {
          if (started) run("terminal.kill", { terminal });
          return;
        }
        // A key can ask for one while one is open. Its terminal stays, as it
        // was left, for the next time it is asked for.
        if (this.dialog) { try { closeOverlay(this.dialog); } catch { /* it is closed */ } }
        this.dialog = openOverlay({
          kind: "dialog", modal: true, width: 0.86, height: 0.88,
          layout: { id: name, type: "column", children: [
            { id: `${name}-bar`, type: "block", content: { mod: "cswap-chrome", props: { dashboard: terminal, of, ...(machine == null ? {} : { machine }) } }, size: { px: 34 } },
            { id: `${name}-terminal`, type: "block", content: { terminal } },
          ] },
        });
      } catch (error) {
        notify({ title: `Could not open ${title}`, body: String(error?.message ?? error), level: "error" });
      } finally {
        this.busy().end(lock, job);
      }
      cx.notify();
    });
  }
  // The bar over a dashboard. Closing ends the terminal, and the dialog with
  // it, unless the dashboard is kept (DASHBOARDS).
  dashboardBar(t) {
    // A bar from before fastgate's has no `of`.
    const { dashboard: terminal, of = "cswap", machine = null } = props();
    const { title, note, keep } = DASHBOARDS[of];
    const close = () => { if (!keep) run("terminal.kill", { terminal }); closeOverlay(props().overlay); };
    return h_flex().size_full().px(12).gap(8).items_center().bg(t.surface).border_b(1).border_color(t.border).text_size(12)
      .child(svg(`mods/cswap-chrome/${of}.svg`).size(14).flex_none().text_color(t.foreground))
      .child(div().font_semibold().text_color(t.foreground).child(title))
      .child(div().truncate().text_color(t.dim).child(machine ? `${note} on ${machine}` : note))
      .child(div().flex_1())
      .child(div().text_color(t.dim).child("esc steps back"))
      .child(div().id("cswap-dashboard-close").px(8).py(2).rounded(5).text_color(t.muted).cursor_pointer()
        .hover(s => s.bg(t.hover).text_color(t.foreground)).on_click(close).child("\u2715"));
  }
  // The footer as high as its rows. Each height is asked for once.
  fitFooter(cx, fastgate) {
    const px = footerHeight(find(layout(), "sidebar-footer")?.size?.px, fastgate);
    if (px === this.footerAsked) return;
    this.footerAsked = px;
    if (px === null || checking()) return;
    cx.spawn(async cx => {
      await cx.sleep(1); // out of render first
      run("layout.resize", { id: "sidebar-footer", px });
    });
  }
  button(id, label, action) {
    const t = theme();
    return div().id(id).size(26).flex_none().flex().items_center().justify_center().rounded(6).text_color(t.muted).hover(s => s.bg(t.hover).text_color(t.foreground))
      .on_mouse_down("left", (_e, cx) => cx.stop_propagation()).on_click(action).child(label);
  }
  render(cx) {
    const t = theme();
    if (props()?.dashboard) return this.dashboardBar(t);
    const collapsed = narrow();
    if (props()?.footer) {
      this.noteActivity();
      this.startPathTimer(cx);
      // The dashboards are the shown machine's; one newly shown is asked at once.
      const machine = machineOnScreen(spaces());
      if (machine !== this.footMachine) {
        this.footMachine = machine;
        if (machine != null && cx) cx.spawn(async (cx) => { await cx.sleep(1); this.readPolicy(cx, machine, FRESH_MS); });
      }
      const fastgate = fastgateRow(machine == null ? shared(POLICY) : this.policies?.get(machine));
      this.fitFooter(cx, fastgate);
      const row = (id, icon, label, dim, action) => h_flex().id(id).h(28).px(8).gap(9).items_center().rounded(8)
        .when(collapsed, el => el.relative().w(32).px(0).justify_center().tooltip(label))
        .text_color(dim ? t.dim : t.muted).hover(s => s.bg(t.hover).text_color(t.foreground)).cursor_pointer()
        .on_click(action).child(svg(`mods/${icon in DASHBOARDS ? "cswap-chrome" : "workspace-chrome"}/${icon}.svg`).size(14))
        .when(!collapsed, el => el.child(label));
      const ready = div().size(6).rounded_full().bg(t.accent);
      return v_flex().size_full().bg(t.chrome).when(collapsed, el => el.items_center())
        .child(this.saveRow(t, collapsed))
        .child(v_flex().w_full().flex_1().border_t(1).border_color(t.border).px(8).pt(4).pb(8).text_size(13)
        .when(collapsed, el => el.px(0).items_center())
        .child(row("settings", "settings", "Settings", false, () => run("app.settings"))
          .when(Boolean(updates().app.ready), el => el.child(collapsed ? ready.absolute().top(5).right(6) : ready)))
        .child(row("cswap", "cswap", "cswap", false, (_e, cx) => this.openDashboard(cx, "cswap")))
        // What fastgate tests and checks on the shown machine: when it is installed there, and cswap's setting shows it.
        .when(fastgate, el => el.child(row("fastgate", "fastgate", "fastgate", false, (_e, cx) => this.openDashboard(cx, "fastgate"))))
        // Every space, by machine; the agents list draws the popup and jumps to the one picked.
        .child(row("spaces", "layers", "Spaces", false, () => run("cswap-agents.spaces")))
        // Every machine: on/off, hidden here, rename, delete, and Add; the agents list draws it.
        .child(row("machines", "server", "Machines", false, () => run("cswap-agents.machines"))));
    }
    return h_flex().size_full().bg(t.chrome).pl(collapsed ? 6 : 14).pr(10).gap(4).items_center().text_size(13.5)
      .when(window()?.platform === "macos" && !window()?.fullscreen && !collapsed, el => el.pl(76))
      .when(!collapsed, el => el.child(h_flex().flex_1().gap(8).items_center().child(image("frame/welcome/herdr.png").size(20).rounded(5)).child(div().font_semibold().text_color(t.foreground).child("Herdr"))))
      .when(!collapsed, el => el.child(this.button("search", svg("mods/workspace-chrome/search.svg").size(15), () => run("mod.open", { name: "picker" }))))
      // On the macOS rail the traffic lights fill the row; the agents list's » unfolds it.
      .when(!(collapsed && window()?.platform === "macos"), el => el.child(this.button("sidebar-toggle", svg("mods/workspace-chrome/sidebar.svg").size(15), toggleSidebar)));
  }
}
