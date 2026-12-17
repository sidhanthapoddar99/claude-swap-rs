// The Restore dialog, from the footer's Restore button: every agent in cswap's
// save, by date or by space, and what a restore would do with it. It lives in
// this mod because it groups its rows as the agents list does (groups.js), and
// a mod cannot import from another; cswap-chrome opens it with `{ restore }`.
// What a row says is in restore-rows.js. The restoring is cswap's
// (src/herdr_saved.rs).

import { div, svg } from "gpui-kit";
import { v_flex, h_flex } from "gpui-base";
import { shared, setShared, spaces, home, notify, closeOverlay, props } from "herdr";
import { BUSY_MARGIN_MS, GROUP_GAP, PINS, gapAbove, heldProgram, nextId } from "./decide.js";
import { duration } from "./groups.js";
import { RESTORE_VIEW, VIEWS, RUNNING, canRestore, movedPins, outcomeOf, readAnswer, restoreGroups, restoreToast, rowState, rowTitle, startupShown, tilde, viewOf, workingOn } from "./restore-rows.js";
import { foldMark, groupHead, icon } from "./spaces.js";

// cswap's sleep settings. cswap-chrome keeps them there from each save reply,
// and this dialog from its own look.
const POLICY = "cswap.sleep.policy";
// Why the restore after a stop of herdr failed, `{ message, at }` (cswap-chrome).
const STARTUP_ERROR = "cswap.restore.error";
// The dialog's request to the list, `{ id, only, flags }`, and the restore it
// is about: `{ id, only, until }`, `taken` once a list works on it, and then
// `done`, the rows it ended with.
export const RESTORE = "cswap.restore";
const RESTORE_RUN = "cswap.restore.run";
// The restores at work in this app. The store outlives the app and this
// module does not, so a run that is not here died with one before it.
const ALIVE = new Set();
// The list drops a request older than 10 s (takeJob).
const TAKE_MS = 11000;
const RESTORE_MS = 600000;
// The columns at a row's right end, so the buttons line up.
const TIME_W = 30;
const CHIP_W = 86;
const DISMISS_W = 22;

const count = (n, word) => `${n} ${word}${n === 1 ? "" : "s"}`;

// How long ago, in words: "just now", "4 min ago", "3 h ago", "2 d ago".
function ago(seconds) {
  if (seconds < 90) return "just now";
  if (seconds < 5400) return `${Math.round(seconds / 60)} min ago`;
  if (seconds < 172800) return `${Math.round(seconds / 3600)} h ago`;
  return `${Math.floor(seconds / 86400)} d ago`;
}

// `tools`: the list's own { cswap }, so cswap is found one way.
export function initRestoreDialog(view, cx, tools) {
  view.r = {
    tools,
    plan: null,
    error: null,
    loading: false,
    // The save before the last, in place of the last.
    previous: false,
    // cswap's sleep settings (POLICY), and which loadPlan is the newest.
    policy: null,
    seq: 0,
    // Restore asleep (--asleep): as cswap's settings have it until the
    // button is clicked (`chosen`); null until they are known.
    asleep: null,
    chosen: false,
    // What the restores seen from here did: cswap's rows, the newest first.
    done: [],
    // The run this dialog saw at work, and the last one it saw ended.
    watched: null,
    ended: null,
    copied: null,
    // Groups folded here. Not kept: a fold left from another day would hide
    // agents that need restoring. Running ones need nothing, so they start folded.
    folded: new Set([RUNNING]),
  };
  loadPlan(view, cx);
}

const flags = (r) => [...(r.previous ? ["--previous"] : []), ...(r.asleep ? ["--asleep"] : [])];

// What a restore would do with every saved agent, from cswap's dry run.
// With "back asleep" on, every restore here passes --asleep. It starts as
// cswap's policy has it: its "herdr restores asleep" setting, and off while
// auto-sleep is off.
function loadPlan(view, cx) {
  const r = view.r;
  // Only the newest answer counts.
  const seq = ++r.seq;
  r.loading = true;
  cx.spawn(async (cx) => {
    let plan = null, error = null;
    try {
      // Asked every time: the copy in shared() is as old as the last save,
      // and the settings may have changed since.
      const p = await r.tools.cswap(["herdr", "sleep-policy", "--json"]);
      if (p.code !== 0) throw new Error(p.stderr || "cswap could not read its sleep settings");
      const policy = JSON.parse(p.stdout);
      if (seq !== r.seq) return;
      if (JSON.stringify(shared(POLICY) ?? null) !== JSON.stringify(policy)) setShared(POLICY, policy);
      r.policy = policy;
      if (!r.chosen) r.asleep = Boolean(policy.restore_asleep);
      const out = await r.tools.cswap(["herdr", "restore", "--dry-run", "--json", ...flags(r)]);
      if (out.code !== 0) throw new Error(out.stderr || "cswap could not read the save");
      plan = readAnswer(out);
    } catch (e) {
      error = String(e?.message ?? e).replace(/^(cswap: )?(error: )?/i, "").trim();
    }
    if (seq !== r.seq) return;
    r.plan = plan;
    r.error = error;
    r.loading = false;
    // Every agent is back: the failed restore after the stop is old news.
    if (plan && !r.previous && shared(STARTUP_ERROR) && !plan.terminals.some(canRestore)) setShared(STARTUP_ERROR, null);
    cx.notify();
  });
  cx.notify();
}

// Restore every agent, or the one named. The agents list does it, because it
// stays when the dialog closes: a program the dialog started would lose its
// answer, and with it the pins to carry over and the toast.
function restore(view, cx, only = null) {
  const r = view.r;
  const id = nextId(shared(RESTORE_RUN));
  setShared(RESTORE_RUN, { id, only, until: id + TAKE_MS });
  setShared(RESTORE, { id, only, flags: flags(r) });
  r.watched = id;
  cx.spawn(async (cx) => {
    await cx.sleep(TAKE_MS);
    if (shared(RESTORE)?.id === id) {
      setShared(RESTORE, null);
      notTaken({ id });
    }
    cx.notify();
  });
  cx.notify();
}

// Take an agent out of the save: it is not to come back. The answer is only
// for this dialog, so the dialog asks cswap itself.
function dismiss(view, cx, terminal) {
  const r = view.r;
  // No plan that is still on its way counts: it lists the agent.
  r.seq++;
  r.loading = true;
  cx.spawn(async (cx) => {
    try {
      const out = await r.tools.cswap(["herdr", "restore", terminal, "--dismiss", "--json"]);
      if (out.code !== 0) throw new Error(out.stderr || "cswap could not take it off the list");
    } catch (error) {
      notify({ title: "Not dismissed", body: String(error?.message ?? error).trim(), level: "error" });
    }
    loadPlan(view, cx);
  });
  cx.notify();
}

// No agents list took the request in time.
export function notTaken(job) {
  if (shared(RESTORE_RUN)?.id === job.id) setShared(RESTORE_RUN, null);
  notify({ title: "Nothing was restored", body: "The agents list did not take the request within 10 s. Try again.", level: "warning" });
}

// The list's side of a restore: run cswap, keep the pins, say how it went.
// `cswap(args, timeout)` runs in the list's own call; `room` is how long
// finding cswap may take first.
export async function runRestore(job, cx, { cswap, room }) {
  const { id, only } = job;
  let done = [];
  ALIVE.add(id);
  setShared(RESTORE_RUN, { id, only, taken: true, until: Date.now() + room + RESTORE_MS + BUSY_MARGIN_MS });
  try {
    done = readAnswer(await cswap(["herdr", "restore", ...(only ? [only] : []), "--json", ...job.flags], RESTORE_MS)).terminals;
    // Keep an agent pinned when it came back in a new terminal.
    const pins = movedPins(shared(PINS) ?? {}, done);
    if (pins) setShared(PINS, pins);
    notify(restoreToast(done));
  } catch (error) {
    notify({ title: "Not restored", body: String(error?.message ?? error), level: "error" });
  } finally {
    ALIVE.delete(id);
    // For an open dialog: what its rows say.
    if (shared(RESTORE_RUN)?.id === id) {
      setShared(RESTORE_RUN, { id, only, done: done.map(({ terminal, session, now, did, started, why, asleep }) => ({ terminal, session, now, did, started, why, asleep })) });
    }
    cx.notify();
  }
}

// A restore has ended: show what it did, and ask cswap for the plan again.
// One that ended while no dialog was open is only cleared; the plan says it.
function takeEnded(view, cx, run) {
  const r = view.r;
  if (r.ended === run.id) return;
  r.ended = run.id;
  cx.spawn(async (cx) => {
    await cx.sleep(1); // out of render first
    if (shared(RESTORE_RUN)?.id === run.id) setShared(RESTORE_RUN, null);
    if (r.watched !== run.id) return;
    r.done = [...run.done, ...r.done];
    loadPlan(view, cx);
  });
}

// Another save, or another way to bring the agents back, or a fresh look: ask
// cswap again. What a restore did before that is old news.
function change(view, cx, what = {}) {
  Object.assign(view.r, what, { done: [] });
  loadPlan(view, cx);
}

function button(t, id, label, on, action) {
  return div().id(id).flex_none().h(24).px(9).flex().items_center().rounded(5)
    .border_1().border_color(t.border).text_size(12)
    .text_color(on ? t.foreground : t.dim)
    .when(on, (el) => el.cursor_pointer().hover((s) => s.bg(t.hover)).on_click(action))
    .child(label);
}

// The two views as one control: the shown one is filled.
function viewToggle(t, view) {
  return h_flex().id("restore-view").flex_none().h(24).p(2).gap(2).rounded(6).border_1().border_color(t.border)
    .children(VIEWS.map((v) => {
      const on = v.id === view;
      return div().id(`restore-view-${v.id}`).h(18).px(8).flex().items_center().rounded(4).text_size(11.5)
        .text_color(on ? t.foreground : t.dim)
        .when(on, (el) => el.bg(t.selected))
        .when(!on, (el) => el.cursor_pointer().hover((s) => s.text_color(t.foreground))
          .on_click((_e, cx) => { setShared(RESTORE_VIEW, v.id); cx.notify(); }))
        .child(v.label);
    }));
}

// A row's state: what needs you in colour, the rest in grey.
function chip(t, state, key) {
  const color = { todo: t.accent, failed: t.blocked, restored: t.done ?? t.accent }[state.kind];
  return h_flex().w(CHIP_W).flex_none().justify_end()
    .child(div().id(`state-${key}`).flex_none().whitespace_nowrap().px(6).h(18).flex().items_center().rounded(5)
      .text_size(10.5).font_medium()
      .when(Boolean(color), (el) => el.bg(color + "26").text_color(color))
      .when(!color, (el) => el.bg(t.hover).text_color(t.muted))
      .when(Boolean(state.tip), (el) => el.tooltip(state.tip))
      .child(state.word));
}

export function restoreDialog(view, t, cx) {
  const r = view.r;
  const plan = r.plan;
  const startup = shared(STARTUP_ERROR);
  const run = shared(RESTORE_RUN);
  const working = workingOn(run, (id) => ALIVE.has(id));
  if (working) r.watched = run.id;
  if (run?.done) takeEnded(view, cx, run);
  const rows = plan?.terminals ?? [];
  const todo = rows.filter(canRestore).length;
  // While a plan is read, the one shown may be for other flags.
  const idle = !working && !run?.done && !r.loading;
  const shownView = viewOf(shared(RESTORE_VIEW), shared("agents.sort"));
  const close = () => closeOverlay(props().overlay);
  const now = Date.now();
  const stateOf = (row) => rowState(row, {
    was: outcomeOf(r.done, row),
    busy: working === row.terminal || (working === "all" && canRestore(row)),
    asleep: Boolean(r.asleep),
  });

  const item = ({ row, state, at, space }) => {
    const key = row.terminal;
    const quiet = state.kind === "running" || state.kind === "asleep";
    const pic = icon(heldProgram(row.agent), 16, t.foreground);
    // Its terminal and name, which cswap's commands take, then its folder;
    // and by date, where no heading says it, its space.
    const below = [
      [row.terminal, row.name].filter(Boolean).join(" "),
      shownView === "date" ? space?.name : null,
      tilde(row.cwd, home()),
    ].filter(Boolean).join(" \u00b7 ");
    return h_flex().id(`restore-${key}`).flex_none().mt(GROUP_GAP).px(8).py(5).gap(9).items_center().rounded(8)
      .hover((s) => s.bg(t.hover))
      .when(Boolean(pic), (el) => el.child(pic))
      .child(v_flex().flex_1().min_w(0).gap(1)
        .child(h_flex().gap(7).items_center()
          .child(div().min_w(0).truncate().text_color(quiet ? t.muted : t.foreground).child(rowTitle(row)))
          .child(div().flex_none().text_size(11.5).text_color(t.dim)
            .child(`${row.agent_name ?? row.agent} on ${row.account}${row.session ? "" : " \u00b7 new conversation"}`)))
        .child(div().truncate().text_size(11.5).text_color(t.dim).child(below))
        .when(Boolean(state.why), (el) => el.child(div().text_size(11.5).text_color(state.kind === "failed" ? t.blocked : t.muted).child(state.why))))
      .child(div().id(`time-${key}`).w(TIME_W).flex_none().text_right().text_size(11).text_color(t.dim)
        .tooltip(row.active_at ? "Since it was last active" : "Since it was saved")
        .child(duration(now - at)))
      .child(chip(t, state, key))
      .child(button(t, `copy-${key}`, r.copied === key ? "Copied" : "Copy command", true, (_e, cx) => {
        cx.write_to_clipboard(row.manual);
        r.copied = key;
        cx.notify();
      }).tooltip("The line that starts it by hand, in a terminal of your own"))
      .child(button(t, `one-${key}`, "Restore", canRestore(row) && idle, (_e, cx) => restore(view, cx, row.terminal)))
      // A column of its own, so the buttons line up with and without it.
      .child(div().w(DISMISS_W).flex_none().when(Boolean(row.waiting) && !r.previous, (el) => el
        .child(div().id(`dismiss-${key}`).h(24).flex().items_center().justify_center().rounded(5).text_color(t.dim)
          .when(idle, (b) => b.cursor_pointer().hover((s) => s.bg(t.hover).text_color(t.foreground))
            .on_click((_e, cx) => dismiss(view, cx, row.terminal)))
          .tooltip("Dismiss: take it off this list. Until then every save keeps it. Its conversation is not deleted.")
          .child("\u2715"))));
  };

  // Headings, folds and gaps as in the agents list.
  let before = null;
  const group = (g) => {
    const open = !r.folded.has(g.id);
    const kind = open ? "open" : "folded";
    const el = v_flex().id(`restore-group-${g.id}`).flex_none().mt(gapAbove(before, kind))
      .child(groupHead(t, { id: `head-${g.id}`, label: g.label, open, count: g.members.length })
        .cursor_pointer()
        .hover((s) => s.text_color(t.foreground))
        .on_click((_e, cx) => {
          open ? r.folded.add(g.id) : r.folded.delete(g.id);
          cx.notify();
        })
        .when(g.todo > 0, (el) => el.child(div().flex_none().text_color(t.accent).child(`${g.todo} to restore`)))
        .child(foldMark(t, open)))
      .when(open, (el) => el.children(g.members.map(item)));
    before = kind;
    return el;
  };
  const groups = restoreGroups(rows, {
    view: shownView, sp: spaces().filter((s) => !s.machine), savedAt: plan?.saved_at, stateOf, now,
  }).map(group);

  const head = r.error ? r.error
    : !plan ? "Reading the save\u2026"
    : `${r.previous ? "The save before the last" : "Saved"} ${ago(Math.max(0, plan.now - plan.saved_at))} \u00b7 ${count(rows.length, "agent")} \u00b7 ${todo} to restore`;
  return v_flex().id("cswap-restore").size_full().min_h(0).p(16).gap(10).bg(t.popover).text_size(13)
    .child(h_flex().gap(8).items_center()
      .child(svg("mods/cswap-chrome/cswap.svg").size(14).flex_none().text_color(t.foreground))
      .child(div().font_semibold().text_size(15).text_color(t.foreground).child("Restore agents"))
      .child(div().flex_1())
      .child(div().id("cswap-restore-close").px(8).py(2).rounded(5).text_color(t.muted).cursor_pointer()
        .hover((s) => s.bg(t.hover).text_color(t.foreground)).on_click(close).child("\u2715")))
    .child(h_flex().gap(8).items_center()
      .child(div().flex_1().min_w(0).text_color(t.muted).child(head))
      .child(viewToggle(t, shownView)))
    .when(startupShown(startup, { previous: r.previous, todo }), (el) => {
      const when = startup.at ? ` ${ago(Math.max(0, Math.round((now - startup.at) / 1000)))}` : "";
      const text = `The restore after herdr was stopped failed${when}: ${startup.message}`;
      return el.child(div().id("cswap-restore-startup").flex_none().text_color(t.blocked).truncate().tooltip(text).child(text));
    })
    .child(div().text_size(11.5).text_color(t.dim).child(r.asleep
      ? `An agent comes back asleep, on its account and in its conversation. Click its row in the agents list to wake it.${r.policy?.keep_pinned_awake ? " A pinned one comes back awake." : ""}`
      : "An agent comes back idle, on its account and in its conversation."))
    .child(v_flex().id("cswap-restore-list").flex_1().min_h(0).overflow_y_scrollbar()
      .when(Boolean(plan) && !rows.length, (el) => el.child(div().px(8).text_color(t.dim).child("The save lists no agent.")))
      .children(groups))
    .child(h_flex().gap(8).items_center()
      .child(button(t, "cswap-restore-previous", r.previous ? "Use the last save" : "Use the save before", idle,
        (_e, cx) => change(view, cx, { previous: !r.previous })))
      .child(button(t, "cswap-restore-reload", "Check again", idle, (_e, cx) => change(view, cx)))
      // Back asleep or awake: cswap's policy picks the start (loadPlan).
      .child(button(t, "cswap-restore-asleep", `${r.asleep ? "\u2713 " : ""}Back asleep`, idle && r.asleep !== null,
        (_e, cx) => change(view, cx, { asleep: !r.asleep, chosen: true }))
        .tooltip("On: each agent comes back asleep and wakes when you click its row. The default is cswap's \"herdr restores asleep\" setting, and off while \"Auto sleep after\" is off."))
      .child(div().flex_1())
      .child(button(t, "cswap-restore-cancel", "Close", true, close))
      .child(button(t, "cswap-restore-all", working === "all" ? "Restoring\u2026" : `Restore all (${todo})`, todo > 0 && idle, (_e, cx) => restore(view, cx))
        .tooltip("Every agent that is not there already")));
}
