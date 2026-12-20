// Which computer the bar is about, and cswap on it. The bar follows the shown
// space: when it is on another machine (`spaces()[i].machine`), the bar's
// accounts, dashboards and agent count are that machine's. No herdr imports:
// node tests load it, and herdr's `exec` is passed in. cswap-status and
// cswap-chrome each carry this same file, since a mod cannot import another
// mod's; test/machine.test.mjs keeps the two copies equal.

// The shown space's machine: null for this computer, and when no space is shown.
export const machineOnScreen = (spaces) => (Array.isArray(spaces) ? spaces.find((s) => s?.active)?.machine ?? null : null);

// "vps/t7" is on the machine "vps"; "t7" is on this computer (null).
export const machineOf = (address) => (typeof address === "string" && address.includes("/") ? address.split("/")[0] : null);

// The agents (or terminals) of one machine.
export const onMachine = (list, machine) => (Array.isArray(list) ? list : []).filter((a) => machineOf(a?.address) === (machine ?? null));

// How long finding cswap may take: each place here, or the one call there.
export const FIND_MS = 10000;

// cswap on another machine: by name, then where its installers put it, in
// that machine's home. One call prints the path of a file it may run, or
// exits 127.
export const FIND = 'for b in cswap "$HOME/.local/bin/cswap" "$HOME/.cargo/bin/cswap"; do p=$(command -v "$b" 2>/dev/null) && [ -f "$p" ] && [ -x "$p" ] && { printf "%s\\n" "$p"; exit 0; }; done; exit 127';

// The last line of a message, without cswap's "Error: " in front.
export const lastLine = (text) => ((text ?? "").trim().split("\n").pop() ?? "").trim().replace(/^Error:\s*/, "");

// cswap on each machine, found once per machine; a failed lookup is tried
// again next time. Every call has a time limit. A call that cannot run
// rejects with one plain line that says why, naming the machine when it is
// not this one. `exec` is herdr's; `home` is this computer's home;
// `offline(machine)` is true when herdr knows the machine is off
// (`machines()`), which only changes the words. `start(f)` runs each program
// (the footer counts them as its own); by default it just runs it.
export class Cswaps {
  constructor(exec, home, offline = () => false) {
    this.exec = exec;
    this.home = home;
    this.offline = offline;
    this.bins = new Map();
  }

  // The path of cswap there. Rejects when it is not installed, or the machine
  // cannot be asked.
  async bin(machine = null, start = (f) => f()) {
    const key = machine ?? "";
    if (this.bins.has(key)) return this.bins.get(key);
    let found = null;
    if (machine == null) {
      for (const bin of ["cswap", `${this.home}/.local/bin/cswap`, `${this.home}/.cargo/bin/cswap`]) {
        try { if ((await start(() => this.exec(bin, ["--version"], { timeout: FIND_MS }))).code === 0) { found = bin; break; } } catch { /* try the next */ }
      }
    } else {
      const r = await this.call(machine, start, () => this.exec("sh", ["-c", FIND], { on: machine, timeout: FIND_MS }), FIND_MS);
      if (r.code === 0) found = lastLine(r.stdout) || null;
    }
    if (!found) throw new Error(machine == null ? "cswap is not installed" : `cswap is not installed on ${machine}`);
    this.bins.set(key, found);
    return found;
  }

  // `cswap <args>` there: { code, stdout, stderr }, whatever its code.
  async run(machine, args, timeout, start = (f) => f()) {
    const bin = await this.bin(machine, start);
    return this.call(machine, start, () => this.exec(bin, args, machine == null ? { timeout } : { on: machine, timeout }), timeout);
  }

  // One program, with a plain reason when it does not answer.
  async call(machine, start, f, timeout) {
    const began = Date.now();
    try {
      return await start(f);
    } catch (e) {
      const line = lastLine(String(e?.message ?? e));
      const where = machine == null ? "" : ` from ${machine}`;
      if (Date.now() - began >= timeout - 1000) throw new Error(`no answer${where} in ${Math.round(timeout / 1000)} s`);
      if (machine == null) throw new Error(line || "cswap did not run");
      if (this.offline(machine)) throw new Error(`${machine} is off or out of reach`);
      throw new Error(`${machine} cannot be reached${line ? `: ${line}` : ""}`);
    }
  }
}
