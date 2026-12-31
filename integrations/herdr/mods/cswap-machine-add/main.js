// Add a machine: herdr's own `machine-add`, larger and with more to see. The
// hosts in ~/.ssh/config to pick from (or type one), the temporary machines and
// the ones already added. A click on a row opens how ssh reaches it, before
// anything connects; only its Add button adds it (`hc machine add`), for good or
// as a temporary one. When the machine needs something first (herdr-core
// installed there, a password, a new host key), the panel says what to run in a
// terminal. Opened as a dialog from the Machines panel (cswap-agents).

import { View, div, svg } from "gpui-kit";
import { v_flex, h_flex, InputState, Input, TextView } from "gpui-base";
import { hc, exec, home, readTextFile, theme, props, closeOverlay } from "herdr";
import { groupsOf, parseConfig, settingsOf, sshArgs } from "./ssh.js";

const I = (name) => `mods/workspace-chrome/${name}.svg`;
const shellArg = (target) => /^[a-z0-9_@%+=:,./-]+$/i.test(target) ? target : "'" + target.replace(/'/g, "'\\''") + "'";

// An Include's files, as ssh finds them: ~ is home, a relative path is
// under ~/.ssh, and a pattern matches files (through sh; none where there's no sh).
async function includeFiles(value) {
  const paths = (value.match(/"[^"]*"|\S+/g) ?? [])
    .map((p) => p.replace(/^"|"$/g, ""))
    .map((p) => (p.startsWith("~/") ? `${home()}/${p.slice(2)}` : p.startsWith("/") || /^[a-z]:[\\/]/i.test(p) ? p : `${home()}/.ssh/${p}`));
  const files = [];
  for (const p of paths) {
    if (!/[*?[]/.test(p)) {
      files.push(p);
      continue;
    }
    // From a Windows program, Git's sh gets the pattern already expanded, one
    // argument per file, unless a space made it quoted: then sh expands it, and
    // takes a backslash as an escape. So read every argument, never split one
    // at its spaces, and give sh slashes.
    const glob = /^[a-z]:/i.test(p) ? p.replace(/\\/g, "/") : p;
    const r = await exec("sh", ["-c", 'IFS=; for p in "$@"; do for f in $p; do [ -f "$f" ] && printf "%s\\n" "$f"; done; done', "sh", glob]).catch(() => null);
    files.push(...(r?.stdout ?? "").split("\n").filter(Boolean));
  }
  return files;
}

// How long `ssh -G` may take: it only reads, but a Match may run a command.
const CONFIG_MS = 10000;

export default class MachineAdd extends View {
  init(_props, cx) {
    this.hosts = null;
    this.added = [];
    this.temporary = [];
    this.open = null; // the row whose configuration shows
    this.config = {}; // row -> { lines } | { error } | "reading"
    this.state = {}; // target -> "adding" | error text
    this.pending = new Set();
    this.commands = {}; // target -> what to run in a terminal
    this.refreshing = false;
    this.typed = "";
    this.input = InputState.new({ placeholder: "user@host" });
    this.input.on("change", (_e, cx) => { this.typed = this.input.value(); cx.notify(); });
    this.input.on("submit", (_e, cx) => this.add(this.typed, cx));
    this.inputFocused = true;
    this.input.on("focus", (_e, cx) => { this.inputFocused = true; cx.notify(); });
    this.input.on("blur", (_e, cx) => { this.inputFocused = false; cx.notify(); });
    this.input.focus();
    cx.timer.after(600, () => this.input.focus());
    this.macs = {}; // target -> { name, core } for an added Mac
    this.opened = {};
    this.handle = cx.focus_handle();
    cx.spawn(async (cx) => {
      this.hosts = await parseConfig(`${home()}/.ssh/config`, { read: (f) => readTextFile(f).catch(() => null), include: includeFiles });
      await this.refresh();
      cx.notify();
    });
    cx.timer.every(3000, (cx) => {
      if ((!this.pending.size && !this.added.length && !this.temporary.length) || this.refreshing) return;
      this.refreshing = true;
      cx.spawn(async (cx) => {
        try {
          await this.refresh();
          cx.notify();
        } finally {
          this.refreshing = false;
        }
      });
    });
  }

  async refresh() {
    const r = await hc(["machine", "ls", "--json"]).catch(() => null);
    try {
      Object.assign(this, groupsOf(r?.code === 0 ? JSON.parse(r.stdout).machines : []));
    } catch {
      Object.assign(this, groupsOf([]));
    }
    for (const target of this.pending) {
      if (!this.isAdded(target)) continue;
      this.pending.delete(target);
      delete this.state[target];
      if (this.typed.trim() === target) {
        this.input.set_value("");
        this.typed = "";
      }
      await this.checkMac(target);
    }
  }

  machineOf(target) {
    return [...this.added, ...this.temporary].find((m) => m.target === target || m.name === target || m.host === target);
  }

  isAdded(target) {
    return Boolean(this.machineOf(target));
  }

  // Open or close a row's configuration. ssh is asked each time it opens, as
  // the config may have changed; what it said last shows meanwhile.
  toggle(key, target, via, cx) {
    this.open = this.open === key ? null : key;
    cx.notify();
    if (this.open !== key) return;
    const args = sshArgs(target, via);
    if (!args) {
      this.config[key] = { error: "Not a plain ssh command, so only the command itself is shown." };
      return;
    }
    this.config[key] ??= "reading";
    cx.spawn(async (cx) => {
      const r = await exec("ssh", args, { timeout: CONFIG_MS }).catch((e) => ({ code: 1, stdout: "", stderr: String(e?.message ?? e) }));
      this.config[key] = r.code === 0 ? { lines: settingsOf(r.stdout, home()) } : { error: (r.stderr ?? "").trim().split("\n").pop() || "ssh could not read its config" };
      cx.notify();
    });
  }

  add(target, cx, temporary = false) {
    target = target.trim();
    if (!target || this.state[target] === "adding") return;
    this.pending.delete(target);
    this.state[target] = "adding";
    cx.notify();
    cx.spawn(async (cx) => {
      const r = await hc(["machine", "add", target, ...(temporary ? ["--temp"] : []), "--json"]).catch((e) => ({ code: 1, stderr: String(e), stdout: "" }));
      let why = null;
      try {
        why = r.code === 0 ? null : (JSON.parse(r.stdout || r.stderr).error ?? { message: (r.stderr || r.stdout).trim() });
      } catch {
        why = { message: (r.stderr || r.stdout || "it didn't answer").trim() };
      }
      if (!why) {
        delete this.state[target];
        this.input.set_value("");
        this.typed = "";
        await this.refresh();
        await this.checkMac(target);
      } else if (["hc_missing", "incompatible", "login_needed", "auth_failed", "host_key"].includes(why.kind) || /password|passphrase|host key|permission denied|login/i.test(why.message ?? "")) {
        const quoted = shellArg(target);
        const command = `hc machine add ${temporary ? "--temp " : ""}${quoted}`;
        this.pending.add(target);
        this.commands[target] = command;
        this.state[target] = `Couldn't add ${target} here: it needs you to answer something (a password, a new host key, or installing herdr-core there). Run \`${command}\` in a terminal. \`hc machine --help\` shows the options.`;
      } else this.state[target] = why.message || "it didn't work";
      await this.refresh();
      cx.notify();
    });
  }

  // macOS asks on its own screen before anything reads Desktop, Documents
  // or Downloads, and the asking program waits: say so once, with the way
  // to allow it for good.
  async checkMac(target) {
    const m = this.machineOf(target);
    if (!m) return;
    const r = await exec("sh", ["-c", 'uname; command -v herdr-core || echo "$HOME/.local/bin/herdr-core"'], { on: m.name }).catch(() => null);
    const [os, core] = (r?.stdout ?? "").trim().split("\n");
    if (os === "Darwin") this.macs[target] = { name: m.name, core: core ?? "~/.local/bin/herdr-core" };
  }

  logoutCard(t, m) {
    const command = `sudo loginctl enable-linger -- ${shellArg(m.logout_linger_user ?? "<user>")}`;
    return v_flex().id(`ma-logout-${m.name}`).mx(10).mb(8).p(12).gap(8).rounded(10)
      .bg(t.blocked + "14").border_1().border_color(t.blocked + "40")
      .child(div().text_size(12.8).font_semibold().text_color(t.foreground).child(`Agents on ${m.name} stop when you disconnect`))
      .child(div().text_size(12.5).line_height("18px").text_color(t.muted)
        .child("The server ends your programs when your last login closes, for example when your laptop sleeps."))
      .child(div().text_size(12.5).text_color(t.muted).child(`Run this on ${m.name} once:`))
      .child(h_flex().gap(8).items_center()
        .child(div().flex_1().min_w(0).text_size(12).text_color(t.foreground).child(command))
        .child(div().id(`ma-logout-copy-${m.name}`).px(10).py(4).rounded(6).bg(t.raised).text_color(t.foreground)
          .text_size(12).cursor_pointer().hover(s => s.bg(t.hover))
          .on_click((_e, cx) => { cx.write_to_clipboard(command); this.copiedCommand = command; cx.notify(); })
          .child(this.copiedCommand === command ? "Copied" : "Copy")));
  }

  macCard(t, target) {
    const mac = this.macs[target];
    return v_flex()
      .mx(10)
      .mb(8)
      .p(12)
      .gap(8)
      .rounded(10)
      .bg(t.blocked + "14")
      .border_1()
      .border_color(t.blocked + "40")
      .child(div().text_size(12.8).font_semibold().text_color(t.foreground).child(`${mac.name} is a Mac: allow its folders once`))
      .child(
        div()
          .text_size(12.5)
          .line_height("18px")
          .text_color(t.muted)
          .child("macOS asks on the Mac's own screen before an agent reads Desktop, Documents or Downloads, and waits until someone answers. Give herdr-core Full Disk Access there and it never asks again: in the list, press + and pick this file:"),
      )
      .child(div().px(8).py(4).rounded(6).bg(t.background).border_1().border_color(t.border).text_size(12).text_color(t.foreground).child(mac.core))
      .child(
        h_flex()
          .gap(8)
          .items_center()
          .child(
            div()
              .id(`ma-mac-${target}`)
              .h(28)
              .px(12)
              .flex()
              .items_center()
              .rounded(7)
              .bg(t.solid)
              .text_color(t.solid_foreground)
              .text_size(12)
              .font_medium()
              .cursor_pointer()
              .hover((s) => s.opacity(0.88))
              .on_click((_e, cx) => {
                exec("open", ["x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles"], { on: mac.name }).catch(() => null);
                this.opened[target] = true;
                cx.notify();
              })
              .child(`Open the setting on ${mac.name}`),
          )
          .when(Boolean(this.opened[target]), (el) => el.child(div().text_size(12).text_color(t.dim).child("It's open on the Mac's screen."))),
      );
  }

  close() {
    closeOverlay(props().overlay);
  }

  key(e, cx) {
    if (e.key === "escape") { this.close(); cx.stop_propagation(); }
  }

  message(t, target) {
    const text = String(this.state[target]).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
    const command = this.commands[target];
    return v_flex().gap(5)
      .child(div().text_size(12).text_color(t.blocked).child(TextView.html(`ma-message-${target}`, `<span>${text}</span>`).selectable(true)))
      .when(this.pending.has(target), (el) => el.child(h_flex().child(div()
        .id(`ma-copy-${target}`).px(10).py(4).rounded(6).bg(t.raised).text_color(t.foreground)
        .text_size(12).cursor_pointer().hover(s => s.bg(t.hover))
        .on_click((_e, cx) => { cx.write_to_clipboard(command); this.copiedCommand = command; cx.notify(); })
        .child(this.copiedCommand === command ? "Copied" : "Copy"))));
  }

  button(t, id, label, onClick) {
    return div().id(id).px(10).h(26).flex_none().flex().items_center().rounded(7).border_1().border_color(t.input).bg(t.raised)
      .text_size(12).font_medium().text_color(t.foreground).cursor_pointer().hover((s) => s.bg(t.hover))
      .on_click((_e, cx) => { cx.stop_propagation(); onClick(cx); })
      .child(label);
  }

  // One host or machine: its name, how it is reached, and Add or its state. A
  // click opens its configuration under it. `key` is its own in the panel,
  // since a host and a machine may share a name.
  row(t, { key, target, label, sub, host = null, machine = null }) {
    const st = this.state[target];
    const open = this.open === key;
    const right = machine
      ? h_flex().flex_none().gap(5).items_center().text_size(12).text_color(machine.state === "connected" ? t.ansi2 : t.dim)
        .when(machine.state === "connected", (el) => el.child(svg(I("circle-check")).size(13))).child(machine.state ?? "added")
      : st === "adding"
        ? h_flex().flex_none().gap(6).items_center().text_size(12).text_color(t.muted).child(svg(I("spinner")).size(12).text_color(t.working).spin(900)).child("Connecting")
        : this.button(t, `ma-add-${key}`, "Add", (cx) => this.add(target, cx));
    return v_flex().flex_none()
      .child(h_flex().id(`ma-row-${key}`).h(40).px(10).gap(10).flex_none().items_center().rounded(8).cursor_pointer()
        .when(open, (el) => el.bg(t.selected)).hover((s) => s.bg(t.hover))
        .on_click((_e, cx) => this.toggle(key, target, machine?.via === true, cx))
        .child(svg(I(open ? "chevron-down" : "chevron-right")).size(13).flex_none().text_color(t.dim))
        .child(svg(I("server")).size(15).flex_none().text_color(t.muted))
        .child(div().flex_none().text_size(13).text_color(t.foreground).child(label))
        .child(div().flex_1().min_w(0).truncate().text_size(12).text_color(t.dim).child(sub ?? ""))
        .child(right))
      .when(open, (el) => el.child(this.details(t, { key, target, host, machine, adding: st === "adding" })))
      .when(typeof st === "string" && st !== "adding", (el) => el.child(div().px(35).pb(6).child(this.message(t, target))))
      .when(Boolean(this.macs[target]), (el) => el.child(this.macCard(t, target)))
      .when(machine?.keeps_running_after_logout === false, (el) => el.child(this.logoutCard(t, machine)));
  }

  // How ssh reaches it: the settings that ssh works out, then the lines of the
  // config they are from, or the machine's own command. A key file is only named.
  details(t, { key, target, host, machine, adding }) {
    const c = this.config[key];
    const line = (label, value) => h_flex().gap(12).items_start().text_size(12.5)
      .child(div().w(130).flex_none().text_color(t.dim).child(label))
      .child(div().flex_1().min_w(0).text_color(t.foreground).child(value));
    const small = (text) => div().text_size(11.5).text_color(t.dim).child(text);
    const short = (path) => path.split(home()).join("~");
    return v_flex().id(`ma-details-${key}`).flex_none().mx(10).mt(2).mb(8).p(12).gap(5).rounded(10).bg(t.background).border_1().border_color(t.border)
      .when(c === undefined || c === "reading", (el) => el.child(small("Asking ssh\u2026")))
      .when(Boolean(c?.error), (el) => el.child(div().text_size(12.5).text_color(t.muted).child(c?.error ?? "")))
      .children((c?.lines ?? []).map(([label, value]) => line(label, value)))
      .when(Boolean(machine?.via), (el) => el.child(line("Command", short(machine?.target ?? ""))))
      .when(Boolean(machine?.session), (el) => el.child(line("Session", String(machine?.session))))
      .when(Boolean(machine?.version), (el) => el.child(line("hc there", String(machine?.version))))
      .when(Boolean(host), (el) => el
        .child(div().pt(6).child(small(`As written in ${short(host?.file ?? "")}, line ${host?.line}`)))
        .child(v_flex().px(10).py(8).rounded(6).bg(t.raised).text_size(12).text_color(t.muted)
          .children((host?.text ?? []).map((l, i) => div().when(i > 0, (s) => s.pl(14)).child(l)))))
      .when(!machine && !adding, (el) => el.child(h_flex().pt(6).gap(10).items_center()
        .child(this.button(t, `ma-temp-${key}`, "Add as temporary", (cx) => this.add(target, cx, true)))
        .child(div().flex_1().min_w(0).text_size(11.5).text_color(t.dim).child("For a short-lived machine: herdr gives it no spaces, so its terminals can't be moved."))));
  }

  // A titled group of rows, or nothing when it has none.
  section(t, title, rows) {
    if (!rows.length) return [];
    return [div().pt(12).pb(6).flex_none().text_size(11.5).font_medium().text_color(t.dim).child(title), ...rows];
  }

  body(t) {
    if (this.hosts === null) return [div().px(10).py(8).text_size(12.5).text_color(t.dim).child("Reading ~/.ssh/config\u2026")];
    const hosts = this.hosts.filter((h) => !this.isAdded(h.alias));
    const machine = (m) => this.row(t, { key: `m-${m.name}`, target: m.target, label: m.name, sub: m.target, machine: m, host: m.via ? null : this.hosts.find((h) => h.alias === m.target || h.aliases.includes(m.target)) });
    return [
      ...this.section(t, "From your ssh config", hosts.map((h) => this.row(t, {
        key: `h-${h.alias}`, target: h.alias, label: h.alias, host: h,
        sub: [h.user, h.hostname].filter(Boolean).join("@") || (h.aliases.length ? `also ${h.aliases.join(", ")}` : ""),
      }))),
      ...(this.hosts.length ? [] : [div().pt(12).text_size(12.5).text_color(t.dim).child("Your ssh config lists no hosts")]),
      ...this.section(t, "Temporary", this.temporary.map(machine)),
      ...this.section(t, "Added", this.added.map(machine)),
    ];
  }

  render() {
    const t = theme();
    const typed = this.typed.trim();
    return v_flex().id("machine-add").track_focus(this.handle).on_key_down((e, cx) => this.key(e, cx))
      .size_full().min_h(0).p(18).bg(t.popover).text_color(t.foreground)
      .child(h_flex().flex_none().items_center()
        .child(div().flex_1().text_size(15).font_semibold().child("Add a machine"))
        .child(div().id("ma-esc").px(6).py(2).rounded(5).text_size(11).text_color(t.dim).cursor_pointer()
          .hover((s) => s.bg(t.hover).text_color(t.foreground)).on_click(() => this.close()).child("Esc")))
      .child(div().pt(6).flex_none().text_size(12.8).line_height("19px").text_color(t.muted)
        .child("Herdr reaches it over ssh, and agents there keep running while your laptop sleeps. Click a machine to see its configuration; nothing connects until you press Add."))
      .child(v_flex().id("ma-list").flex_1().min_h(0).overflow_y_scrollbar().children(this.body(t)))
      .child(div().pt(12).pb(6).flex_none().text_size(11.5).font_medium().text_color(t.dim).child("Or type how ssh reaches it"))
      .child(h_flex().flex_none().gap(8)
        .child(Input.new(this.input).flex_1().h(34).px(10).gap(6).items_center().rounded(8).border_1()
          .border_color(this.inputFocused ? t.accent : t.input).bg(t.background).text_size(13).text_color(t.foreground))
        .child(div().id("ma-add-typed").h(34).px(14).flex().items_center().rounded(8).bg(t.solid).text_color(t.solid_foreground)
          .text_size(12.5).font_medium().when(!typed, (el) => el.opacity(0.4)).cursor_pointer()
          .on_click((_e, cx) => this.add(this.typed, cx)).child("Add")))
      .when(Boolean(typed && this.state[typed] && this.state[typed] !== "adding" && !this.hosts?.some((h) => h.alias === typed)), (el) => el.child(div().pt(6).flex_none().child(this.message(t, typed))));
  }
}
