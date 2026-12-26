import { View, div, svg, PathBuilder } from "gpui-kit";
import { h_flex, v_flex, Popover } from "gpui-base";
import { spaces, agents, machines, theme, run, window, keys, exec, home, checking, nextCommand, shared, setShared } from "herdr";
import { RING_PX, accountLines, askedMark, byAgent, fitRings, hoverText, lastFetched, mainWindow, oldNote, oneNote, readList, reading, refreshBusy, refreshKey, refreshNote, refreshedKeys, ringArc, ringColors, ringed, sinceText } from "./usage.js";
import { Cswaps, FIND_MS, lastLine, machineOnScreen, onMachine } from "./machine.js";

// herdr's bottom bar (a clone of `workspace-status`), with one ring per
// account after the agent count: how much of its main limit is used, in its
// agent's colour. A click on the rings, or between them,
// opens every account's usage above them.
// The numbers are cswap's last refresh (`cswap list --json` reads only its
// own files). Only the popup's refresh buttons and the palette command ask
// the vendors, through `cswap refresh`: the header's for every account, the
// one at the end of an account's line for that account alone. Opening,
// hovering and the minute's read never do.
// It follows the shown space's machine, as its left label does: on another
// machine the rings, the popup, the refresh and the agent count are that
// machine's, read by running its cswap there (machine.js). Each machine keeps
// its last answer, so a switch back shows numbers at once and then reads.

// How often cswap is asked. The time left counts down between two reads.
const READ_MS = 60000;
// How long a refresh may take: each vendor gets 26 s a request and agy 30 s,
// and cswap asks every account at once.
const REFRESH_MS = 90000;
// How long `cswap list --json` may take, here or on another machine.
const LIST_MS = 20000;
// How long a refresh may hold its claim: finding cswap, the refresh and the
// read after it, with room to spare, so no other copy starts one meanwhile.
const CLAIM_MS = FIND_MS + REFRESH_MS + LIST_MS + 5000;
// A machine switched to is read again, unless its last read began this recently.
const FRESH_MS = 15000;
// How often the open popup's "3m ago" is checked, to count it up.
const TICK_MS = 10000;
const RING_STROKE = 2.4;
// How often a refresh of every account looks for those that already answered:
// Antigravity takes seconds, the others well under one.
const POLL_MS = 500;
// The refresh button's column, at the end of the header and of each account.
const BUTTON_PX = 20;
// The strip of rings is as high as the bar inside its border (28px).
const STRIP_PX = 27;

function formatShortcut(keys, mac) {
  const labels = mac
    ? { control: "⌃", alt: "⌥", shift: "⇧", platform: "⌘", function: "Fn" }
    : { control: "Ctrl", alt: "Alt", shift: "⇧", platform: "Super", function: "Fn" };
  const modifier = new Map([
    ["ctrl", "control"], ["alt", "alt"], ["shift", "shift"], ["fn", "function"],
    ["cmd", "platform"], ["super", "platform"], ["win", "platform"],
    ["secondary", mac ? "platform" : "control"],
  ]);
  const keyLabels = new Map([...Object.entries(labels), ["escape", "Esc"], ["pageup", "Page Up"], ["pagedown", "Page Down"]]);
  const lowerAscii = text => text.replace(/[A-Z]/g, letter => letter.toLowerCase());

  return (keys ?? "").split(/\p{White_Space}+/u).filter(Boolean).map(stroke => {
    const parts = stroke.split("-");
    const held = new Set();
    let key;
    for (let i = 0; i < parts.length; i++) {
      const part = parts[i];
      const lower = lowerAscii(part);
      const mod = modifier.get(lower);
      if (mod) {
        held.add(mod);
      } else if (i === parts.length - 1) {
        if (/^[A-Z]$/.test(part)) held.add("shift");
        key = lower;
      } else if (parts[i + 1] === "" && stroke.endsWith("-")) {
        key = "-";
        break;
      } else if (parts[i + 1].length > 1 && parts[i + 1].startsWith(">")) {
        key = part;
        i++;
      } else {
        return stroke;
      }
    }
    // A modifier-only stroke presses the first held key in GPUI's priority order.
    if (key === undefined) {
      key = ["shift", "control", "alt", "platform", "function"].find(mod => held.has(mod));
      if (key === undefined) return stroke;
      held.delete(key);
    }
    const first = [...key][0] ?? "";
    const label = keyLabels.get(key) ?? first.toUpperCase() + key.slice(first.length);
    return [...Object.keys(labels).filter(mod => held.has(mod)).map(mod => labels[mod]), label].join(mac ? "" : " ");
  }).join(", ");
}

// A colour for a severity of use, as cswap's own pages grade it.
const levelColor = (t, pct) => (pct >= 90 ? t.blocked : pct >= 75 ? (t.ansi3 ?? t.foreground) : t.foreground);

export default class CswapStatus extends View {
  init(_props, cx) {
    this.room = null;
    this.open = false;
    this.machine = machineOnScreen(spaces());
    this.cswap = new Cswaps(exec, home(), (m) => (Array.isArray(machines()) ? machines() : []).some((x) => x?.name === m && x.layout === "unavailable"));
    if (checking()) return;
    this.read(cx);
    cx.timer.every(READ_MS, (cx) => {
      // The agents run on while the window is away; their usage can wait.
      if (window()?.visible === false) return;
      this.read(cx);
    });
    cx.timer.every(TICK_MS, (cx) => {
      // Another copy's refresh ended on a machine this one saw busy: its
      // numbers are in that machine's cswap now. The machine on screen is
      // read at once; another one at its next switch, however recent its read.
      for (const [key, s] of this.slots ?? []) {
        const machine = key || null;
        if (!s.otherBusy || this.busy(Date.now(), machine) || this.pending(Date.now(), machine).size) continue;
        s.otherBusy = false;
        if (machine === this.machine) this.read(cx, machine);
        else s.readAt = 0;
      }
      // The open popup's "3m ago" counts up between reads, and a refresh
      // that ran out its time stops spinning.
      if (this.open && (this.since() !== this.shownSince || this.busy() !== this.shownBusy || [...this.pending()].join() !== this.shownPending)) cx.notify();
    });
    // A key or the palette: "cswap-status.usage" opens the popup and
    // closes it again; "cswap-status.refresh" opens it and
    // presses its refresh button, for those who would rather not click.
    cx.spawn(async (cx) => {
      for (;;) {
        const command = await nextCommand();
        if (command === "usage") {
          this.open = !this.open && Boolean(this.drawn);
          if (this.open) this.read(cx);
          else if (!this.refreshing) this.note = null;
        } else if (command === "refresh") {
          this.open ||= Boolean(this.drawn);
          this.refresh(cx);
        }
        cx.notify();
      }
    });
  }

  // What the bar knows of one machine (null: this computer): its last list,
  // why there is none now (`problem`, other machines only), the read and the
  // refresh in flight, whether another copy's refresh was seen there
  // (`otherBusy`), and the line a refresh left. `ones` holds the accounts
  // being refreshed alone, and `waiting` what each account said when a refresh
  // of all began (askedMark), until it answers. Each question gets a number
  // (`asked`), and an answer older than the one shown (`shown`) is dropped.
  slot(machine = this.machine) {
    this.slots ??= new Map();
    const key = machine ?? "";
    if (!this.slots.has(key)) this.slots.set(key, { list: null, problem: null, asked: 0, shown: 0, reading: false, readAt: 0, refreshing: false, ones: new Set(), waiting: new Map(), otherBusy: false, note: null });
    return this.slots.get(key);
  }
  // The machine on screen's.
  get list() { return this.slot().list; }
  set list(v) { this.slot().list = v; }
  get note() { return this.slot().note; }
  set note(v) { this.slot().note = v; }
  get refreshing() { return this.slot().refreshing; }

  // Ask one machine's cswap for every account, once at a time. Its answer
  // goes to that machine's own slot, so one that comes back after a switch
  // never shows on another machine. A failed read here keeps the last good
  // one: its own read times say how old it is.
  read(cx, machine = this.machine) {
    const s = this.slot(machine);
    if (s.reading) return;
    s.reading = true;
    s.readAt = Date.now();
    cx.spawn(async (cx) => {
      try {
        await this.update(machine);
      } finally {
        s.reading = false;
        cx.notify();
      }
    });
  }

  // cswap's accounts there, `{ list }`, or `{ problem }` (readList).
  async ask(machine) {
    try {
      return readList(await this.cswap.run(machine, ["list", "--json"], LIST_MS), machine);
    } catch (e) {
      return { problem: String(e?.message ?? e) };
    }
  }

  // Ask, and show the answer unless one to a later question already is.
  async update(machine) {
    const n = ++this.slot(machine).asked;
    const got = await this.ask(machine);
    this.take(machine, got, n);
    return got;
  }

  // This computer keeps its last list through a failed read, as it always
  // did. Another machine shows why instead of numbers that may be its last.
  take(machine, got, n = ++this.slot(machine).asked) {
    const s = this.slot(machine);
    if (n < s.shown) return;
    if (got?.list) {
      s.list = got.list;
      s.problem = null;
      s.shown = n;
      // Those that answered the refresh of all are done waiting.
      for (const a of got.list) if (s.waiting.has(a?.key) && s.waiting.get(a.key) !== askedMark(a)) s.waiting.delete(a.key);
    } else if (machine != null) {
      s.problem = got?.problem ?? "cswap did not answer";
      s.shown = n;
    }
  }

  // The header's refresh button or "cswap-status.refresh": cswap fetches every
  // enabled, signed-in account from its vendor once, all at the same time. The
  // list is read again twice a second meanwhile, so an account's new numbers show
  // as soon as it answered, and once more at the end. One at a time on each
  // machine; an account keeps its last numbers until it answers, and for good
  // when it does not, with a line that says so.
  refresh(cx) {
    const machine = machineOnScreen(spaces());
    const s = this.slot(machine);
    if (this.busy(Date.now(), machine)) return;
    s.refreshing = true;
    s.waiting = new Map(ringed(s.list).map((a) => [a.key, askedMark(a)]));
    let looking = false;
    const poll = cx.timer.every(POLL_MS, (cx) => {
      if (looking || !s.refreshing) return;
      looking = true;
      cx.spawn(async (cx) => {
        // A look that fails says nothing: the read at the end does.
        const n = ++s.asked;
        try {
          const got = await this.ask(machine);
          if (got.list && s.refreshing) this.take(machine, got, n);
        } finally {
          looking = false;
          cx.notify();
        }
      });
    });
    this.fetch(cx, machine, null, (failed, got, since, out) => refreshNote(failed, got.list ?? null, since, refreshedKeys(out)), () => {
      poll.cancel();
      s.waiting = new Map();
      s.refreshing = false;
    });
  }

  // The button at the end of an account's line: cswap fetches that account
  // and no other. Several accounts can be on their way at once.
  refreshOne(cx, account) {
    const machine = machineOnScreen(spaces());
    const s = this.slot(machine);
    if (this.pending(Date.now(), machine).has(account.key)) return;
    s.ones.add(account.key);
    this.fetch(cx, machine, account.key, (failed, got, _since, out) => oneNote(account, failed, got.list ?? null, out), () => s.ones.delete(account.key));
  }

  // Run `cswap refresh`, for one account when `account` is its key, then read
  // the list again. `noteOf` makes the line under the header out of what
  // happened; `ended` runs whatever happened.
  fetch(cx, machine, account, noteOf, ended) {
    const s = this.slot(machine);
    const key = refreshKey(machine, account);
    const since = Date.now();
    // Every copy of the bar sees this claim; only this run may end it.
    const id = `${since}-${Math.random().toString(36).slice(2)}`;
    setShared(key, { id, until: since + CLAIM_MS });
    s.note = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        let failed = null;
        let out = "";
        let ran = true;
        try {
          const r = await this.cswap.run(machine, account == null ? ["refresh"] : ["refresh", account], REFRESH_MS);
          out = r.stdout;
          if (r.code !== 0) failed = lastLine(r.stderr) || `cswap refresh ended with code ${r.code}`;
        } catch (e) {
          // cswap did not run or did not answer: asking it again would only wait again.
          ran = false;
          failed = String(e?.message ?? e) || "cswap refresh did not run";
        }
        // Read again after cswap ran, even when it failed: it kept what it did fetch.
        let got = { problem: failed };
        if (ran) got = await this.update(machine);
        else this.take(machine, got);
        const note = noteOf(failed, got, since, out);
        // Timed by that machine's own clock, as the fetches that answer it are.
        s.note = note && { ...note, made: lastFetched(s.list) ?? 0 };
      } finally {
        if (shared(key)?.id === id) setShared(key, null);
        ended();
        cx.notify();
      }
    });
  }

  // Is a refresh of every account running on that machine, here or in another
  // copy of the bar?
  busy(now = Date.now(), machine = this.machine) {
    return this.slot(machine).refreshing || refreshBusy(shared(refreshKey(machine)), now);
  }

  // The accounts with a ring whose new numbers are on their way: refreshed
  // alone, or not yet heard from in a refresh of all. Another copy of the bar
  // says only that its refresh of all runs, so then it is all of them.
  pending(now = Date.now(), machine = this.machine) {
    const s = this.slot(machine);
    const all = !s.refreshing && this.busy(now, machine);
    return new Set(ringed(s.list).map((a) => a.key)
      .filter((key) => all || s.waiting.has(key) || s.ones.has(key) || refreshBusy(shared(refreshKey(machine, key)), now)));
  }

  // The shown space went to another machine: its last numbers show at once,
  // and it is read again, out of the draw, unless it was read a moment ago.
  follow(cx) {
    if (checking() || !cx) return;
    const machine = this.machine;
    cx.spawn(async (cx) => {
      await cx.sleep(1);
      if (machine === this.machine && Date.now() - this.slot(machine).readAt >= FRESH_MS) this.read(cx, machine);
    });
  }

  // Why this machine's rings are grey: another machine whose cswap could not
  // be read, or that is read for the first time. Null when there are numbers.
  away() {
    if (this.machine == null) return null;
    const s = this.slot();
    return s.problem ?? (s.list == null ? `Reading usage on ${this.machine}\u2026` : null);
  }

  // "3m ago" for the newest fetch, or null when nothing was fetched yet.
  since() {
    const at = lastFetched(this.list);
    return at == null ? null : sinceText(Date.now() - at);
  }

  // The palette key as actually bound, not a hardcoded one; without a
  // binding the hint stays useful ("commands") instead of lying.
  hint() {
    const b = keys().find((k) => k.section === "global" && k.action === "app.palette");
    const key = formatShortcut(b?.keys, window()?.platform === "macos");
    return key ? `${key}  commands` : "commands";
  }

  render(cx) {
    const t = theme();
    const space = spaces().find(s => s.active);
    const machine = machineOnScreen(spaces());
    if (machine !== this.machine) {
      this.machine = machine;
      this.follow(cx);
    }
    // agents() lists every machine's; the count is the shown machine's.
    const list = onMachine(agents(), machine);
    const needs = list.filter(a => a.status === "blocked").length;
    const label = (icon, text) => h_flex().gap(6).items_center().child(svg(`mods/workspace-chrome/${icon}.svg`).size(13)).child(text);
    return h_flex().size_full().px(14).gap(16).items_center().bg(t.chrome).border_t(1).border_color(t.border).text_size(11.8).text_color(t.muted)
      .child(label(space?.machine ? "server" : "monitor", space?.machine ?? "This computer"))
      .when(Boolean(space?.branch), el => el.child(label("branch", space.branch)))
      .child(h_flex().flex_none().gap(6).items_center().child(div().size(6).rounded(3).bg(t.dim)).child(`${list.length} ${list.length === 1 ? "agent" : "agents"}`)
        .when(needs > 0, el => el.child(div().text_color(t.blocked).child(`· ${needs} ${needs === 1 ? "needs" : "need"} you`))))
      .child(this.rings(t))
      .child(div().id("palette").flex_none().text_color(t.dim).on_click(() => run("app.palette")).child(this.hint()));
  }

  // The rings take the room between the agent count and the palette hint,
  // and no more: those that do not fit become `+2`.
  // On another machine with no numbers now, the rings are grey: one for each
  // account it last listed, or a single one, and the hover says why.
  rings(t) {
    const now = Date.now();
    const away = this.away();
    const known = byAgent(ringed(this.list)).flatMap((g) => g.accounts);
    const accounts = away && !known.length ? [{ key: "away", name: this.machine, windows: [] }] : known;
    const { shown, more } = fitRings(accounts.length, this.room ?? 0);
    this.drawn = shown > 0 || more > 0;
    // No ring at all closes the popup, so it never opens by itself later.
    if (!this.drawn) this.open = false;
    return h_flex().id("cswap-usage-rings").flex_1().min_w(0).overflow_hidden().items_center()
      .on_size_change((size, cx) => {
        if (this.room != null && Math.abs(size.width - this.room) < 1) return;
        this.room = size.width;
        cx.notify();
      })
      .when(this.drawn, (el) => el.child(this.popover(t,
        h_flex().id("cswap-usage-strip").flex_none().h(STRIP_PX).gap(6).items_center().cursor_pointer()
          .children(accounts.slice(0, shown).map((a) => this.ring(t, a, now, away)))
          .when(more > 0, (s) => s.child(
            div().id("cswap-usage-more").flex_none().px(3).rounded(4).text_color(t.dim).hover((h) => h.bg(t.hover).text_color(t.foreground))
              .tooltip(away ?? accounts.slice(shown).map((a) => hoverText(a, reading(a, mainWindow(a.windows), now))).join("\n"))
              .child(`+${more}`))))));
  }

  // One account's ring: its main window's use in its agent's colour over a
  // track of that colour, or a grey empty ring when that is not known. Old
  // numbers are drawn faded (ringColors).
  ring(t, a, now, away = null) {
    const r = away ? { pct: null, old: null, left: null, why: away } : reading(a, mainWindow(a.windows), now);
    const geo = ringArc(r.pct ?? 0, RING_PX, RING_STROKE);
    const circle = (b) => b
      .move_to(geo.start.x, geo.start.y)
      .arc_to(geo.r, geo.r, 0, false, true, geo.c, geo.c + geo.r)
      .arc_to(geo.r, geo.r, 0, false, true, geo.start.x, geo.start.y);
    const arc = (b) => (geo.bottom ? b.arc_to(geo.r, geo.r, 0, false, true, geo.bottom.x, geo.bottom.y) : b);
    const paint = (path, color) => globalThis.window.paint_path(path, color).absolute().top(0).left(0).size_full();
    const track = circle(PathBuilder.stroke(RING_STROKE)).build();
    // A cswap without `color` draws the arc in the theme's muted colour.
    const colors = ringColors(a.color ?? null, r, t.border);
    const color = colors.arc ?? t.muted;
    const fill = r.pct == null || geo.empty ? null
      : geo.full ? circle(PathBuilder.stroke(RING_STROKE)).build()
      : arc(PathBuilder.stroke(RING_STROKE).move_to(geo.start.x, geo.start.y)).arc_to(geo.r, geo.r, 0, false, true, geo.end.x, geo.end.y).build();
    return div().id(`cswap-usage-ring-${a.key}`).flex_none().relative().size(RING_PX).rounded_full()
      .tooltip(a.key === "away" ? away : hoverText(a, r))
      .child(paint(track, colors.track))
      .when(Boolean(fill), (el) => el.child(paint(fill, color)));
  }

  // The strip of rings, from the first to the last and the gaps between them:
  // a click anywhere in it opens the popup, growing up from the bar. A second
  // click, Esc or a click beside it closes it.
  popover(t, trigger) {
    return Popover.new("cswap-usage").anchor("bottom_left")
      .open(this.open)
      .on_open_change((open, cx) => {
        this.open = open;
        if (open) this.read(cx);
        else if (!this.refreshing) this.note = null;
        cx.notify();
      })
      .trigger(trigger)
      .content(this.open ? this.popup(t) : div());
  }

  // Every account with a ring, by agent: its name, a bar for each window,
  // how much is used and left, and the time to the reset.
  // On another machine with no numbers now, only the one line on why.
  popup(t) {
    const now = Date.now();
    const away = this.away();
    const groups = away ? [] : byAgent(ringed(this.list));
    const pending = this.pending(now);
    this.shownPending = [...pending].join();
    const s = this.slot();
    if ([...pending].some((key) => !s.waiting.has(key) && !s.ones.has(key))) s.otherBusy = true;
    // A later fetch, by the dashboard or the sampler, answers the line.
    const note = away ? { text: away, detail: null } : this.note && !(lastFetched(this.list) > this.note.made) ? this.note : null;
    const high = Math.max(160, Math.min(520, (globalThis.window?.viewport_size?.()?.height ?? 600) - 80));
    return v_flex().id("cswap-usage-popup").w(428).max_h(high).mb(6).p(10).gap(10).rounded(8).border_1().border_color(t.border).bg(t.popover ?? t.surface).shadow_lg()
      .text_size(12).text_color(t.foreground)
      .child(this.header(t))
      .when(Boolean(note), (el) => el.child(div().id("cswap-usage-note").text_size(11).text_color(t.ansi3 ?? t.dim)
        .when(Boolean(note?.detail), (s) => s.tooltip(note.detail)).child(note?.text ?? "")))
      .child(v_flex().id("cswap-usage-list").min_h(0).flex_1().overflow_y_scrollbar().gap(10)
        .children(groups.map((g) => this.section(t, g, now, pending))));
  }

  // `Usage` (`Usage · vps` on another machine), and on the right when the
  // numbers were fetched and the refresh button, a spinner while a refresh runs.
  // While the bar has no numbers for this machine (`away`), no time either.
  header(t) {
    const busy = this.busy();
    const away = this.away();
    this.shownBusy = busy;
    if (busy && !this.refreshing) this.slot().otherBusy = true;
    this.shownSince = this.since();
    const button = this.button(t, "cswap-usage-refresh", busy, busy ? "Refreshing usage\u2026" : "Refresh usage", (cx) => this.refresh(cx));
    return h_flex().gap(8).items_center()
      .child(div().font_semibold().child(this.machine ? `Usage \u00b7 ${this.machine}` : "Usage"))
      .child(div().flex_1())
      .when(!away, (el) => el.child(div().text_color(t.dim).text_size(11).child(this.shownSince ?? "never fetched")))
      .child(button);
  }

  // A refresh button, `BUTTON_PX` wide: a spinner that takes no click while its
  // refresh runs.
  button(t, id, busy, tip, press, color = t.muted) {
    return div().id(id).size(BUTTON_PX).flex_none().flex().items_center().justify_center().rounded(4)
      .tooltip(tip)
      .when(!busy, (el) => el.cursor_pointer().hover((s) => s.bg(t.hover)).on_click((_e, cx) => press(cx)))
      .child(busy
        ? svg("mods/workspace-chrome/spinner.svg").size(12).text_color(t.dim).spin(900)
        : svg("mods/cswap-status/refresh.svg").size(12).text_color(color));
  }

  section(t, g, now, pending) {
    return v_flex().gap(4)
      .child(h_flex().gap(6).items_center()
        .child(div().size(7).rounded_full().bg(g.color ?? t.muted))
        .child(div().font_semibold().text_color(g.color ?? t.foreground).child(g.name)))
      .children(g.accounts.map((a) => {
        const lines = accountLines(a, now);
        // Why the numbers may be off, once per account, as cswap's Usage page says it.
        const old = oldNote(lines);
        return v_flex().gap(2).pl(13)
          .children(lines.map((line, i) => this.line(t, a, line, i, pending.has(a.key))))
          .when(Boolean(old), (el) => el.child(div().pl(10).truncate().text_size(11).text_color(t.ansi3 ?? t.dim).child(old)));
      }));
  }

  // One window: the account's name on its main line, the window's name on
  // the thin ones under it. The time column holds the longest one,
  // `~23h 59m`, and no number ever wraps into the line below. The main line
  // ends in the account's own refresh button; the others keep its room free,
  // so the columns stay one under the other.
  line(t, a, line, i, busy) {
    const color = a.color ?? t.muted;
    const known = line.pct != null;
    const bar = div().flex_1().min_w(0).h(line.main ? 5 : 3).rounded_full().bg(t.hover).relative()
      .when(known, (el) => el.child(div().absolute().top(0).left(0).h_full().rounded_full()
        .w(`${line.pct}%`).bg(color).when(Boolean(line.old), (s) => s.opacity(0.4))));
    const name = line.main
      ? div().w(108).flex_none().truncate().text_color(t.foreground).child(a.name)
      : div().w(108).flex_none().truncate().pl(10).text_color(t.dim).text_size(11).child(line.name ?? "");
    const tip = line.old ? `${line.name ?? "limit"} \u00b7 ${line.old}` : line.name ?? "";
    const cells = h_flex().id(`cswap-usage-line-${a.key}-${i}`).flex_1().min_w(0).gap(8).items_center().tooltip(tip)
      .child(name)
      .child(known ? bar : div().flex_1().min_w(0).truncate().text_color(t.dim).text_size(11).child(line.why))
      .child(div().w(32).flex_none().whitespace_nowrap().text_right().text_color(known ? (line.old ? t.dim : levelColor(t, line.pct)) : t.dim)
        .when(!line.main, (s) => s.text_size(11)).child(known ? `${line.pct}%` : ""))
      .child(div().w(54).flex_none().whitespace_nowrap().text_right().text_color(t.dim).text_size(11).child(known ? `${100 - line.pct}% left` : ""))
      .child(div().w(68).flex_none().whitespace_nowrap().text_right().text_color(line.left?.startsWith("~") ? (t.ansi3 ?? t.muted) : t.muted)
        .when(!line.main, (s) => s.text_size(11)).child(known ? line.left ?? "" : ""));
    return h_flex().gap(8).items_center().h(line.main ? 20 : 15).child(cells)
      .child(line.main
        ? this.button(t, `cswap-usage-refresh-${a.key}`, busy, busy ? `Refreshing ${a.name}\u2026` : `Refresh ${a.name} only`, (cx) => this.refreshOne(cx, a), t.dim)
        : div().w(BUTTON_PX).flex_none());
  }
}
