import { View, div, svg, PathBuilder } from "gpui-kit";
import { h_flex, v_flex, Popover } from "gpui-base";
import { spaces, agents, theme, run, window, keys, exec, home, checking, nextCommand, shared, setShared } from "herdr";
import { REFRESH_KEY, RING_PX, accountLines, anchorFor, byAgent, fitRings, hoverText, lastFetched, mainWindow, oldNote, reading, refreshBusy, refreshNote, refreshedKeys, ringArc, ringColors, ringed, sinceText } from "./usage.js";

// herdr's bottom bar (a clone of `workspace-status`), with one ring per
// account after the agent count: how much of its main limit is used, in its
// agent's colour. A click on a ring opens every account's usage above it.
// The numbers are cswap's last refresh (`cswap list --json` reads only its
// own files). Only the popup's refresh button and its palette command ask
// the vendors, through `cswap refresh`; opening, hovering and the minute's
// read never do.

// How often cswap is asked. The time left counts down between two reads.
const READ_MS = 60000;
// How long a refresh may take: each vendor gets 26 s a request and agy 30 s,
// and cswap asks every account at once.
const REFRESH_MS = 90000;
// How often the open popup's "3m ago" is checked, to count it up.
const TICK_MS = 10000;
const RING_STROKE = 2.4;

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

// cswap by name, then where its installers put it: the app's PATH may lack
// them. The same lookup as cswap-chrome's, which a mod cannot import.
async function cswapPath() {
  for (const bin of ["cswap", `${home()}/.local/bin/cswap`, `${home()}/.cargo/bin/cswap`]) {
    try { if ((await exec(bin, ["--version"], { timeout: 10000 })).code === 0) return bin; } catch { /* try the next */ }
  }
  return null;
}

// The last line of a program's message, for a short note, without cswap's
// "Error: " in front.
const lastLine = (text) => ((text ?? "").trim().split("\n").pop() ?? "").trim().replace(/^Error:\s*/, "");

// A colour for a severity of use, as cswap's own pages grade it.
const levelColor = (t, pct) => (pct >= 90 ? t.blocked : pct >= 75 ? (t.ansi3 ?? t.foreground) : t.foreground);

export default class CswapStatus extends View {
  init(_props, cx) {
    this.list = null;
    this.room = null;
    this.open = null;
    this.refreshing = false;
    this.note = null;
    // Each new list counts one up, so a read begun before it is dropped.
    this.gen = 0;
    if (checking()) return;
    this.read(cx);
    cx.timer.every(READ_MS, (cx) => {
      // The agents run on while the window is away; their usage can wait.
      if (window()?.visible === false) return;
      this.read(cx);
    });
    cx.timer.every(TICK_MS, (cx) => {
      // Another copy's refresh ended: its numbers are in cswap now.
      if (this.otherBusy && !this.busy()) { this.otherBusy = false; this.read(cx); }
      // The open popup's "3m ago" counts up between reads, and a refresh
      // that ran out its time stops spinning.
      if (this.open && (this.since() !== this.shownSince || this.busy() !== this.shownBusy)) cx.notify();
    });
    // A key or the palette: "cswap-status.usage" opens the popup over the
    // first ring and closes it again; "cswap-status.refresh" opens it and
    // presses its refresh button, for those who would rather not click.
    cx.spawn(async (cx) => {
      for (;;) {
        const command = await nextCommand();
        if (command === "usage") {
          this.open = this.open ? null : this.first;
          if (this.open) this.read(cx);
          else if (!this.refreshing) this.note = null;
        } else if (command === "refresh") {
          this.open ??= this.first ?? null;
          this.refresh(cx);
        }
        cx.notify();
      }
    });
  }

  // Ask cswap for every account, once at a time. A failed read keeps the
  // last good one: its own read times say how old it is.
  read(cx) {
    if (this.reading) return;
    this.reading = true;
    const gen = this.gen;
    cx.spawn(async (cx) => {
      try {
        const list = await this.ask();
        // A refresh that ended meanwhile brought a newer list.
        if (list && gen === this.gen) this.take(list);
      } finally {
        this.reading = false;
        cx.notify();
      }
    });
  }

  // cswap's accounts, or null: anything but a list of them keeps the last.
  async ask() {
    try {
      this.bin ??= await cswapPath();
      if (!this.bin) return null;
      const r = await exec(this.bin, ["list", "--json"], { timeout: 20000 });
      if (r.code !== 0) return null;
      const list = JSON.parse(r.stdout);
      return Array.isArray(list) ? list : null;
    } catch {
      return null;
    }
  }

  take(list) {
    this.list = list;
    this.gen += 1;
  }

  // The refresh button or "cswap-status.refresh", and nothing else: cswap
  // fetches every enabled, signed-in account from its vendor once, then the
  // list is read again. One at a time; the popup keeps the last numbers
  // meanwhile, and keeps them for every account the refresh did not fetch,
  // with a line that says so.
  refresh(cx) {
    const since = Date.now();
    if (this.busy(since)) return;
    // Every copy of the bar sees this claim; only this run may end it.
    const id = `${since}-${Math.random().toString(36).slice(2)}`;
    setShared(REFRESH_KEY, { id, until: since + REFRESH_MS + 5000 });
    this.refreshing = true;
    this.note = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        let failed = null;
        let out = "";
        try {
          this.bin ??= await cswapPath();
          if (!this.bin) failed = "cswap was not found";
          else {
            const r = await exec(this.bin, ["refresh"], { timeout: REFRESH_MS });
            out = r.stdout;
            if (r.code !== 0) failed = lastLine(r.stderr) || `cswap refresh ended with code ${r.code}`;
          }
        } catch (e) {
          failed = Date.now() - since >= REFRESH_MS - 1000 ? `no answer in ${REFRESH_MS / 1000} s` : lastLine(String(e?.message ?? e)) || "cswap refresh did not run";
        }
        // Read again even after a failure: cswap kept what it did fetch.
        const list = this.bin ? await this.ask() : null;
        if (list) this.take(list);
        const note = refreshNote(failed, list, since, refreshedKeys(out));
        this.note = note && { ...note, made: Date.now() };
      } finally {
        if (shared(REFRESH_KEY)?.id === id) setShared(REFRESH_KEY, null);
        this.refreshing = false;
        cx.notify();
      }
    });
  }

  // Is a refresh running here or in another copy of the bar?
  busy(now = Date.now()) {
    return this.refreshing || refreshBusy(shared(REFRESH_KEY), now);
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

  render() {
    const t = theme();
    const space = spaces().find(s => s.active);
    const list = agents();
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
  rings(t) {
    const now = Date.now();
    const accounts = byAgent(ringed(this.list)).flatMap((g) => g.accounts);
    const { shown, more } = fitRings(accounts.length, this.room ?? 0);
    this.first = shown ? accounts[0].key : more ? "more" : null;
    // A refresh or a resize can take away the ring the popup hangs on. It
    // moves to `+N` or the first ring in this same draw, so no notify.
    const keys = [...accounts.slice(0, shown).map((a) => a.key), ...(more ? ["more"] : [])];
    this.open = anchorFor(this.open, keys);
    return h_flex().id("cswap-usage-rings").flex_1().min_w(0).overflow_hidden().gap(6).items_center()
      .on_size_change((size, cx) => {
        if (this.room != null && Math.abs(size.width - this.room) < 1) return;
        this.room = size.width;
        cx.notify();
      })
      .children(accounts.slice(0, shown).map((a) => this.popover(t, a.key, this.ring(t, a, now))))
      .when(more > 0, (el) => el.child(this.popover(t, "more",
        div().id("cswap-usage-more").flex_none().px(3).rounded(4).text_color(t.dim).hover((s) => s.bg(t.hover).text_color(t.foreground))
          .tooltip(accounts.slice(shown).map((a) => hoverText(a, reading(a, mainWindow(a.windows), now))).join("\n"))
          .child(`+${more}`))));
  }

  // One account's ring: its main window's use in its agent's colour over a
  // track of that colour, or a grey empty ring when that is not known. Old
  // numbers are drawn faded (ringColors).
  ring(t, a, now) {
    const r = reading(a, mainWindow(a.windows), now);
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
    return div().id(`cswap-usage-ring-${a.key}`).flex_none().relative().size(RING_PX).rounded_full().cursor_pointer()
      .tooltip(hoverText(a, r))
      .child(paint(track, colors.track))
      .when(Boolean(fill), (el) => el.child(paint(fill, color)));
  }

  // A ring that opens the popup over itself, growing up from the bar. A
  // second click, Esc or a click beside it closes it.
  popover(t, key, trigger) {
    return Popover.new(`cswap-usage-${key}`).anchor("bottom_left")
      .open(this.open === key)
      .on_open_change((open, cx) => {
        if (open) { this.open = key; this.read(cx); } else if (this.open === key) { this.open = null; if (!this.refreshing) this.note = null; }
        cx.notify();
      })
      .trigger(trigger)
      .content(this.open === key ? this.popup(t) : div());
  }

  // Every account with a ring, by agent: its name, a bar for each window,
  // how much is used and left, and the time to the reset.
  popup(t) {
    const now = Date.now();
    const groups = byAgent(ringed(this.list));
    // A later fetch, by the dashboard or the sampler, answers the line.
    const note = this.note && !(lastFetched(this.list) > this.note.made) ? this.note : null;
    const high = Math.max(160, Math.min(520, (globalThis.window?.viewport_size?.()?.height ?? 600) - 80));
    return v_flex().id("cswap-usage-popup").w(380).max_h(high).mb(6).p(10).gap(10).rounded(8).border_1().border_color(t.border).bg(t.popover ?? t.surface).shadow_lg()
      .text_size(12).text_color(t.foreground)
      .child(this.header(t))
      .when(Boolean(note), (el) => el.child(div().id("cswap-usage-note").text_size(11).text_color(t.ansi3 ?? t.dim)
        .when(Boolean(note?.detail), (s) => s.tooltip(note.detail)).child(note?.text ?? "")))
      .child(v_flex().id("cswap-usage-list").min_h(0).flex_1().overflow_y_scrollbar().gap(10)
        .children(groups.map((g) => this.section(t, g, now))));
  }

  // `Usage`, and on the right when the numbers were fetched and the refresh
  // button, a spinner while a refresh runs.
  header(t) {
    const busy = this.busy();
    this.shownBusy = busy;
    if (busy && !this.refreshing) this.otherBusy = true;
    this.shownSince = this.since();
    const button = div().id("cswap-usage-refresh").size(20).flex_none().flex().items_center().justify_center().rounded(4)
      .tooltip(busy ? "Refreshing usage\u2026" : "Refresh usage")
      .when(!busy, (el) => el.cursor_pointer().hover((s) => s.bg(t.hover)).on_click((_e, cx) => this.refresh(cx)))
      .child(busy
        ? svg("mods/workspace-chrome/spinner.svg").size(12).text_color(t.dim).spin(900)
        : svg("mods/cswap-status/refresh.svg").size(12).text_color(t.muted));
    return h_flex().gap(8).items_center()
      .child(div().font_semibold().child("Usage"))
      .child(div().flex_1())
      .child(div().text_color(t.dim).text_size(11).child(this.shownSince ?? "never fetched"))
      .child(button);
  }

  section(t, g, now) {
    return v_flex().gap(4)
      .child(h_flex().gap(6).items_center()
        .child(div().size(7).rounded_full().bg(g.color ?? t.muted))
        .child(div().font_semibold().text_color(g.color ?? t.foreground).child(g.name)))
      .children(g.accounts.map((a) => {
        const lines = accountLines(a, now);
        // Why the numbers may be off, once per account, as cswap's Usage page says it.
        const old = oldNote(lines);
        return v_flex().gap(2).pl(13)
          .children(lines.map((line, i) => this.line(t, a, line, i)))
          .when(Boolean(old), (el) => el.child(div().pl(10).truncate().text_size(11).text_color(t.ansi3 ?? t.dim).child(old)));
      }));
  }

  // One window: the account's name on its main line, the window's name on
  // the thin ones under it.
  line(t, a, line, i) {
    const color = a.color ?? t.muted;
    const known = line.pct != null;
    const bar = div().flex_1().min_w(0).h(line.main ? 5 : 3).rounded_full().bg(t.hover).relative()
      .when(known, (el) => el.child(div().absolute().top(0).left(0).h_full().rounded_full()
        .w(`${line.pct}%`).bg(color).when(Boolean(line.old), (s) => s.opacity(0.4))));
    const name = line.main
      ? div().w(108).flex_none().truncate().text_color(t.foreground).child(a.name)
      : div().w(108).flex_none().truncate().pl(10).text_color(t.dim).text_size(11).child(line.name ?? "");
    const tip = line.old ? `${line.name ?? "limit"} \u00b7 ${line.old}` : line.name ?? "";
    return h_flex().id(`cswap-usage-line-${a.key}-${i}`).gap(8).items_center().h(line.main ? 20 : 15).tooltip(tip)
      .child(name)
      .child(known ? bar : div().flex_1().min_w(0).truncate().text_color(t.dim).text_size(11).child(line.why))
      .child(div().w(30).flex_none().text_right().text_color(known ? (line.old ? t.dim : levelColor(t, line.pct)) : t.dim)
        .when(!line.main, (s) => s.text_size(11)).child(known ? `${line.pct}%` : ""))
      .child(div().w(54).flex_none().text_right().text_color(t.dim).text_size(11).child(known ? `${100 - line.pct}% left` : ""))
      .child(div().w(52).flex_none().text_right().text_color(line.left?.startsWith("~") ? (t.ansi3 ?? t.muted) : t.muted)
        .when(!line.main, (s) => s.text_size(11)).child(known ? line.left ?? "" : ""));
  }
}
