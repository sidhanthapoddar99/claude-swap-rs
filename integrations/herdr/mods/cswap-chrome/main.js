import { View, div, image, svg } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import { theme, run, props, window, shared, setShared, updates, layout, terminals, agents, panes, spaces, focused, checking, hc, exec, home, openOverlay, closeOverlay, notify, nextCommand } from "herdr";
import { ownCall, Busy } from "./runs.js";

// The sidebar's chrome with two more rows in the footer: cswap, which opens
// the cswap dashboard in a terminal over the window, and Spaces, which asks
// the agents list for its Spaces popup. Closing the dashboard ends it, so
// nothing keeps fetching usage in the background.
const DASHBOARD = "cswap-dashboard";

// cswap's sleep settings, from every save reply: { auto_sleep_minutes,
// restore_asleep, label }. Kept in shared so the restore dialog reads them too.
const POLICY = "cswap.sleep.policy";
// The label a sleeping agent's terminal carries (cswap sets and clears it).
const ASLEEP = "cswap.asleep";
// States in which an agent or sub-agent is busy and stays awake.
const TURN = new Set(["working", "blocked", "error"]);

// cswap by name, then where its installers put it: the app's PATH may lack
// them. `start(f)` starts each lookup (see starter).
async function cswapPath(start) {
  for (const bin of ["cswap", `${home()}/.local/bin/cswap`, `${home()}/.cargo/bin/cswap`]) {
    try { if ((await start(() => exec(bin, ["--version"]))).code === 0) return bin; } catch { /* try the next */ }
  }
  return null;
}

// How a program starts: in a call of cx's copy (ownCall), owned by the view
// `owner`, when there is a cx; here and now otherwise.
const starter = (cx, owner) => (cx ? (f) => ownCall(cx, f, owner) : (f) => f());

// Room for finding cswap (three places, 10 s each) and for an answer that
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

const count = (n, word) => `${n} ${word}${n === 1 ? "" : "s"}`;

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
  // Keys can open the dashboard and the restore dialog too:
  // "<keys>": "cswap-chrome.dashboard" or "cswap-chrome.restore" in keys.json.
  init(_props, cx) {
    if (props()?.restore) { this.loadPlan(cx); return; }
    if (!props()?.footer) return;
    // Which agent runs where is written down for `cswap herdr restore`.
    // cswap is asked every minute and writes when a save is due: the time
    // between saves is its own setting.
    // While the window is not on screen the agents still run and change, so
    // saving goes on, but cswap is asked every 10 minutes instead of every one.
    this.checkSave(cx, false);
    this.hiddenMinutes = 0;
    cx.timer.every(60000, (cx) => {
      if (window()?.visible === false && ++this.hiddenMinutes % 10) return;
      if (window()?.visible !== false) this.hiddenMinutes = 0;
      this.checkSave(cx, false);
    });
    this.checkPath(cx);
    this.startPathTimer(cx);
    cx.spawn(async cx => {
      for (;;) {
        const command = await nextCommand();
        if (command === "dashboard") this.openDashboard(cx);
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
  // A cswap command. The footer passes its own cx, so its commands never
  // belong to the restore dialog's calls.
  async cswap(args, timeout = 30000, cx = null) {
    const start = starter(cx, this);
    this.bin ??= await cswapPath(start);
    if (!this.bin) throw new Error("cswap is not installed");
    return start(() => exec(this.bin, args, { timeout }));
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
  checkPath(cx) {
    const run = this.busy().start("path", PROBE_MS + 60000 + MARGIN_MS);
    if (!run) return;
    cx.spawn(async (cx) => {
      try { await this.pathCheck(cx); } finally { this.busy().end("path", run); }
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
    const run = this.busy().start("save", PROBE_MS + 30000 + MARGIN_MS);
    if (!run) return;
    cx.spawn(async cx => {
      try {
        const r = await this.cswap(["herdr", "save", ...(byHand ? [] : ["--auto"]), "--json"], 30000, cx);
        if (r.code !== 0) throw new Error(r.stderr || "cswap could not save");
        this.saved = JSON.parse(r.stdout);
        this.saveError = null;
        if (byHand) notify({ title: `Saved ${count(this.saved.agents, "agent")}`, body: "cswap herdr restore brings them back after a stop." });
        else this.afterSave(cx);
      } catch (error) {
        this.saveError = String(error?.message ?? error).trim().split("\n")[0];
        if (byHand) notify({ title: "Not saved", body: this.saveError, level: "error" });
      } finally {
        this.busy().end("save", run);
      }
      cx.notify();
    });
  }
  // ------------------------------------------------------------------ sleep
  // What a save reply asks of the sleep side. After a herdr stop, with
  // "herdr restores asleep" on, the saved agents come back asleep, once. Otherwise,
  // with auto-sleep on, agents idle for longer than its timer fall asleep.
  // Never while `herdr-app check` loads the mod: that runs init for real.
  afterSave(cx) {
    const s = this.saved;
    const p = s?.sleep;
    if (!p || checking()) return;
    if (JSON.stringify(shared(POLICY) ?? null) !== JSON.stringify(p)) setShared(POLICY, p);
    if (s.pending && p.restore_asleep && this.restoreAsleep(cx)) return;
    if (p.auto_sleep_minutes > 0) this.autoSleep(cx, p.auto_sleep_minutes);
  }
  // `cswap herdr restore --asleep`, once per herdr stop: the save being
  // restored is remembered by its time, so a reload or a failed restore does
  // not run it again. Then the save is read again, which ends "pending".
  restoreAsleep(cx) {
    const key = String(this.saved.saved_at ?? "none");
    if (localStorage.getItem("restoredAsleep") === key) return false;
    localStorage.setItem("restoredAsleep", key);
    cx.spawn(async cx => {
      try {
        const r = await this.cswap(["herdr", "restore", "--asleep", "--json"], 600000, cx);
        if (!r.stdout.trim()) throw new Error(r.stderr.trim() || "cswap did not answer");
        const done = JSON.parse(r.stdout).terminals ?? [];
        const back = done.filter(row => row.did === "run" || (row.did === "typed" && row.started)).length;
        const failed = done.filter(row => row.did === "failed" || (row.did === "typed" && !row.started)).length;
        if (back || failed) notify({
          title: failed ? `${count(failed, "agent")} did not come back` : `${count(back, "agent")} back, asleep`,
          body: failed ? "herdr was stopped. Open Restore in the sidebar to see why." : "herdr was stopped. Each agent is back in its place, asleep. Click its row to wake it.",
          level: failed ? "warning" : "info",
        });
      } catch (error) {
        notify({ title: "Agents not restored", body: String(error?.message ?? error), level: "error" });
      }
      this.checkSave(cx, false);
    });
    return true;
  }
  // Put to sleep, one at a time, each agent that has been idle or done for
  // longer than the timer. Each sleep takes 1 to 3 seconds, so the list is
  // checked again before each one. cswap refuses what it must (a turn,
  // helpers at work, an unknown conversation); a refusal is skipped quietly
  // and not tried again until that agent's state changes.
  autoSleep(cx, minutes) {
    if (this.busy().has("sleep")) return;
    const due = this.sleepy(minutes);
    if (!due.length) return;
    const run = this.busy().start("sleep", PROBE_MS + due.length * 60000 + MARGIN_MS);
    if (!run) return;
    cx.spawn(async cx => {
      try {
        for (const address of due) {
          if (!this.sleepy(minutes).includes(address)) continue;
          const stamp = this.idleSince(address);
          try {
            const r = await this.cswap(["herdr", "sleep", address, "--json"], 60000, cx);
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
    return { now, all, live, looked };
  }
  // The agents due to sleep now, longest idle first. Only agents at the top
  // (no live parent) on this machine, idle or done, not asleep, not looked
  // at (including side peek), and with no sub-agent below them in a turn.
  sleepy(minutes) {
    const { now, all, live, looked } = this.noteActivity();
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
        && !looked.has(k.address) && !kept.has(k.address)
        && now - this.idleSince(k.address) > minutes * 60000
        && this.refused.get(k.address) !== this.idleSince(k.address))
      .sort((x, y) => this.idleSince(x.address) - this.idleSince(y.address))
      .map(k => k.address);
  }
  // When an agent was last active (focused, shown, working, or viewed).
  idleSince(address) {
    return this.lastActive?.get(address) ?? Date.now();
  }
  openRestore() {
    openOverlay({ mod: "cswap-chrome", kind: "dialog", modal: true, width: 720, height: 520, props: { restore: true } });
  }
  // The row over the footer's line: when the agents were last written down,
  // a button to do it now, and the way to the restore dialog.
  saveRow(t, collapsed) {
    const s = this.saved;
    const pending = Boolean(s?.pending);
    // The clock moves between two answers of cswap.
    const age = s?.saved_at == null ? null : ago(Math.max(0, Math.round(Date.now() / 1000) - s.saved_at));
    const text = this.saveError ? "save: cswap failed"
      : !s ? "\u2026"
      : pending ? `herdr was stopped \u00b7 ${count(s.agents, "agent")} to restore`
      : age == null ? "nothing saved yet"
      : `saved ${age} \u00b7 ${count(s.agents, "agent")}`;
    const note = this.saveError ? this.saveError
      : pending ? "The saved list is from before herdr was stopped. Restore brings the agents back; Save writes down what runs now instead."
      : !s ? ""
      : (s.every_minutes ? `cswap saves every ${s.every_minutes} min, which you can change in its settings.`
        : "Automatic saving is off in cswap's settings.")
        + (s.sleep?.auto_sleep_minutes > 0 ? ` Agents idle for ${s.sleep.auto_sleep_minutes} min fall asleep.` : "");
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
  // ----------------------------------------------------- the restore dialog
  // What a restore would do with every saved agent, from cswap's dry run.
  // With "back asleep" on (cswap's "herdr restores asleep" setting by default),
  // every restore here passes --asleep.
  loadPlan(cx) {
    this.loading = true;
    cx.spawn(async cx => {
      try {
        if (this.asleep == null) {
          const known = shared(POLICY);
          if (known) this.asleep = Boolean(known.restore_asleep);
          else {
            const p = await this.cswap(["herdr", "sleep-policy", "--json"]);
            this.asleep = p.code === 0 ? Boolean(JSON.parse(p.stdout).restore_asleep) : false;
          }
        }
        const r = await this.cswap(["herdr", "restore", "--dry-run", "--json", ...this.restoreFlags()]);
        if (r.code !== 0) throw new Error(r.stderr || "cswap could not read the save");
        this.plan = JSON.parse(r.stdout);
        this.planError = null;
      } catch (error) {
        this.plan = null;
        this.planError = String(error?.message ?? error).replace(/^(cswap: )?(error: )?/i, "").trim();
      }
      this.loading = false;
      cx.notify();
    });
    cx.notify();
  }
  restoreFlags() {
    return [...(this.previous ? ["--previous"] : []), ...(this.asleep ? ["--asleep"] : [])];
  }
  // Restore every agent, or the one named. The answer says what became of each.
  restore(cx, only) {
    if (this.working) return;
    this.working = only ?? "all";
    cx.spawn(async cx => {
      try {
        const args = ["herdr", "restore", ...(only ? [only] : []), "--json", ...this.restoreFlags()];
        const r = await this.cswap(args, 600000);
        const done = JSON.parse(r.stdout).terminals;
        this.outcome ??= new Map();
        for (const row of done) this.outcome.set(row.terminal, row);
        const back = done.filter(row => row.did === "run" || (row.did === "typed" && row.started)).length;
        const failed = done.filter(row => row.did === "failed" || (row.did === "typed" && !row.started)).length;
        notify({
          title: failed ? `${count(failed, "agent")} did not start` : back ? `${count(back, "agent")} restored` : "Nothing to restore",
          body: failed ? "Look at the list: Copy gives the line to start one by hand."
            : this.asleep ? "Each is back asleep. Click its row to wake it in its conversation." : "Each is back in its conversation, idle.",
          level: failed ? "error" : "info",
        });
      } catch (error) {
        notify({ title: "Not restored", body: String(error?.message ?? error), level: "error" });
      }
      this.working = null;
      this.loadPlan(cx);
    });
    cx.notify();
  }
  restoreDialog(t) {
    const close = () => closeOverlay(props().overlay);
    const plan = this.plan;
    const rows = plan?.terminals ?? [];
    const can = (row) => row.did === "typed" || row.did === "run";
    const todo = rows.filter(can).length;
    const button = (id, label, on, action) => div().id(id).flex_none().h(24).px(9).flex().items_center().rounded(5)
      .border_1().border_color(t.border).text_size(12)
      .text_color(on ? t.foreground : t.dim)
      .when(on, el => el.cursor_pointer().hover(s => s.bg(t.hover)).on_click(action))
      .child(label);
    const what = (row) => {
      const was = this.outcome?.get(row.terminal);
      if (this.working === row.terminal || (this.working === "all" && can(row))) return ["starting\u2026", t.muted];
      if (was?.did === "failed") return [`not started: ${was.why}`, t.accent];
      if (was?.did === "typed" && !was.started) return ["typed, but not seen running yet: look at the terminal", t.accent];
      const asleep = was?.asleep || row.asleep;
      if (was?.did === "run") return [`started again as ${was.now}${asleep ? ", asleep" : ""}`, t.muted];
      if (was?.did === "typed") return [asleep ? "back in its terminal, asleep" : "started again in its terminal", t.muted];
      if (row.did === "typed") return [asleep ? "its terminal is back at a shell: it comes back asleep there" : "its terminal is back at a shell: start it there", t.foreground];
      if (row.did === "run") return [asleep ? "its terminal is gone: a new one starts, asleep" : "its terminal is gone: start a new one", t.foreground];
      return [row.why, t.dim];
    };
    const item = (row) => {
      const [text, color] = what(row);
      return h_flex().id(`restore-${row.terminal}`).flex_none().px(10).py(6).gap(10).items_center().rounded(5).hover(s => s.bg(t.hover))
        .child(v_flex().flex_1().min_w(0).gap(1)
          .child(h_flex().gap(8).items_center()
            .child(div().flex_none().font_semibold().text_color(t.foreground).child(row.name ? `${row.terminal} ${row.name}` : row.terminal))
            .child(div().flex_1().min_w(0).truncate().text_color(t.muted).child(`${row.agent_name ?? row.agent} on ${row.account}${row.session ? "" : " \u00b7 new conversation"}`)))
          .child(div().truncate().text_size(11.5).text_color(color).child(text))
          .when(Boolean(row.cwd), el => el.child(div().truncate().text_size(11).text_color(t.dim).child(row.cwd))))
        .child(button(`copy-${row.terminal}`, this.copied === row.terminal ? "Copied" : "Copy command", true, (_e, cx) => {
          cx.write_to_clipboard(row.manual);
          this.copied = row.terminal;
          cx.notify();
        }))
        .child(button(`one-${row.terminal}`, "Restore", can(row) && !this.working, (_e, cx) => this.restore(cx, row.terminal)));
    };
    const head = this.planError ? this.planError
      : !plan ? "Reading the save\u2026"
      : `${this.previous ? "The save before the last" : "Saved"} ${ago(Math.max(0, plan.now - plan.saved_at))} \u00b7 ${count(rows.length, "agent")} \u00b7 ${todo} to restore`;
    return v_flex().id("cswap-restore").size_full().min_h(0).p(16).gap(10).bg(t.popover).text_size(13)
      .child(h_flex().gap(8).items_center()
        .child(svg("mods/cswap-chrome/cswap.svg").size(14).flex_none().text_color(t.foreground))
        .child(div().font_semibold().text_size(15).text_color(t.foreground).child("Restore agents"))
        .child(div().flex_1())
        .child(div().id("cswap-restore-close").px(8).py(2).rounded(5).text_color(t.muted).cursor_pointer()
          .hover(s => s.bg(t.hover).text_color(t.foreground)).on_click(close).child("\u2715")))
      .child(div().text_color(t.muted).child(head))
      .child(div().text_size(11.5).text_color(t.dim).child(this.asleep
        ? "Each agent comes back asleep, on its account and in its conversation: it holds almost no memory until you click its row to wake it. Restore does one, Restore all does every one that is not running. If one does not start, Copy command gives the line to run by hand in a terminal of your own."
        : "Each agent comes back idle, on its account and in its conversation. Restore does one, Restore all does every one that is not running. If one does not start, Copy command gives the line to run by hand in a terminal of your own."))
      .child(v_flex().id("cswap-restore-list").flex_1().min_h(0).overflow_y_scrollbar().children(rows.map(item)))
      .child(h_flex().gap(8).items_center()
        .child(button("cswap-restore-previous", this.previous ? "Use the last save" : "Use the save before", !this.working, (_e, cx) => {
          this.previous = !this.previous;
          this.outcome = null;
          this.loadPlan(cx);
        }))
        .child(button("cswap-restore-reload", "Check again", !this.working && !this.loading, (_e, cx) => this.loadPlan(cx)))
        // Back asleep or awake: cswap's "herdr restores asleep" setting picks the start.
        .child(button("cswap-restore-asleep", `${this.asleep ? "✓ " : ""}Back asleep`, !this.working && this.asleep != null, (_e, cx) => {
          this.asleep = !this.asleep;
          this.outcome = null;
          this.loadPlan(cx);
        }).tooltip("On: each agent comes back asleep and wakes when you click its row. The default is cswap's \"herdr restores asleep\" setting."))
        .child(div().flex_1())
        .child(button("cswap-restore-cancel", "Close", true, close))
        .child(button("cswap-restore-all", this.working === "all" ? "Restoring\u2026" : `Restore all (${todo})`, todo > 0 && !this.working, (_e, cx) => this.restore(cx))));
  }
  // The dashboard in a hidden terminal of its own, shown as a dialog: a bar
  // with a close button over the terminal. One at a time: a dashboard that is
  // still running is shown again instead of starting a second.
  openDashboard(cx) {
    const run = this.busy().start("dashboard", PROBE_MS + 30000 + MARGIN_MS);
    if (!run) return;
    cx.spawn(async cx => {
      try {
        let terminal = terminals().find(t => t.name === DASHBOARD && t.state === "live")?.address;
        if (!terminal) {
          // Found once, as the save and PATH checks find it.
          this.bin ??= await cswapPath(starter(cx, this));
          const bin = this.bin;
          if (!bin) throw new Error("cswap is not installed");
          const r = await ownCall(cx, () => hc(["run", "--bg", "--json", "--no-parent", "--no-notify", "--rm", "--name", DASHBOARD, "--cwd", home(), "--", bin, "dashboard", "usage"]), this);
          if (r.code !== 0) throw new Error(r.stderr || "could not start cswap");
          terminal = JSON.parse(r.stdout).address;
        }
        openOverlay({
          kind: "dialog", modal: true, width: 0.86, height: 0.88,
          layout: { id: "cswap-dashboard", type: "column", children: [
            { id: "cswap-dashboard-bar", type: "block", content: { mod: "cswap-chrome", props: { dashboard: terminal } }, size: { px: 34 } },
            { id: "cswap-dashboard-terminal", type: "block", content: { terminal } },
          ] },
        });
      } catch (error) {
        notify({ title: "Could not open cswap", body: String(error?.message ?? error), level: "error" });
      } finally {
        this.busy().end("dashboard", run);
      }
      cx.notify();
    });
  }
  // The bar over the dashboard. Closing ends the terminal, and the dialog with it.
  dashboardBar(t) {
    const terminal = props().dashboard;
    const close = () => { run("terminal.kill", { terminal }); closeOverlay(props().overlay); };
    return h_flex().size_full().px(12).gap(8).items_center().bg(t.surface).border_b(1).border_color(t.border).text_size(12)
      .child(svg("mods/cswap-chrome/cswap.svg").size(14).flex_none().text_color(t.foreground))
      .child(div().font_semibold().text_color(t.foreground).child("cswap"))
      .child(div().truncate().text_color(t.dim).child("accounts and usage"))
      .child(div().flex_1())
      .child(div().text_color(t.dim).child("esc steps back"))
      .child(div().id("cswap-dashboard-close").px(8).py(2).rounded(5).text_color(t.muted).cursor_pointer()
        .hover(s => s.bg(t.hover).text_color(t.foreground)).on_click(close).child("\u2715"));
  }
  button(id, label, action) {
    const t = theme();
    return div().id(id).size(26).flex_none().flex().items_center().justify_center().rounded(6).text_color(t.muted).hover(s => s.bg(t.hover).text_color(t.foreground))
      .on_mouse_down("left", (_e, cx) => cx.stop_propagation()).on_click(action).child(label);
  }
  render(cx) {
    const t = theme();
    if (props()?.dashboard) return this.dashboardBar(t);
    if (props()?.restore) return this.restoreDialog(t);
    const collapsed = narrow();
    if (props()?.footer) {
      this.noteActivity();
      this.startPathTimer(cx);
      const row = (id, icon, label, dim, action) => h_flex().id(id).h(28).px(8).gap(9).items_center().rounded(8)
        .when(collapsed, el => el.relative().w(32).px(0).justify_center().tooltip(label))
        .text_color(dim ? t.dim : t.muted).hover(s => s.bg(t.hover).text_color(t.foreground)).cursor_pointer()
        .on_click(action).child(svg(icon === "cswap" ? "mods/cswap-chrome/cswap.svg" : `mods/workspace-chrome/${icon}.svg`).size(14))
        .when(!collapsed, el => el.child(label));
      const ready = div().size(6).rounded_full().bg(t.accent);
      return v_flex().size_full().bg(t.chrome).when(collapsed, el => el.items_center())
        .child(this.saveRow(t, collapsed))
        .child(v_flex().w_full().flex_1().border_t(1).border_color(t.border).px(8).pt(4).pb(8).text_size(13)
        .when(collapsed, el => el.px(0).items_center())
        .child(row("settings", "settings", "Settings", false, () => run("app.settings"))
          .when(Boolean(updates().app.ready), el => el.child(collapsed ? ready.absolute().top(5).right(6) : ready)))
        .child(row("cswap", "cswap", "cswap", false, (_e, cx) => this.openDashboard(cx)))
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
