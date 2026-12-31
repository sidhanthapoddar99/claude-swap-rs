// Which machine the bar is about, and cswap on it (machine.js), with a fake
// herdr `exec`: this computer, another machine, one that is off, one that
// does not answer, and one without cswap.
import { test } from "node:test";
import assert from "node:assert/strict";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { execFileSync, spawnSync } from "node:child_process";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Cswaps, FIND, FIND_MS, machineOf, machineOnScreen, onMachine } from "../mods/cswap-status/machine.js";

const read = (path) => readFileSync(new URL(path, import.meta.url), "utf8");

test("cswap-status and cswap-chrome carry the same machine.js", () => {
  assert.equal(read("../mods/cswap-chrome/machine.js"), read("../mods/cswap-status/machine.js"));
});

test("cswap-agents and cswap-status carry the same machine-icons.js", () => {
  assert.equal(read("../mods/cswap-agents/machine-icons.js"), read("../mods/cswap-status/machine-icons.js"));
});

test("the machine on screen is the shown space's, else this computer", () => {
  assert.equal(machineOnScreen([{ active: false, machine: "vps" }, { active: true, machine: null }]), null);
  assert.equal(machineOnScreen([{ active: false, machine: null }, { active: true, machine: "vps" }]), "vps");
  assert.equal(machineOnScreen([{ active: false, machine: "vps" }]), null, "nothing shown");
  assert.equal(machineOnScreen([]), null);
  assert.equal(machineOnScreen(null), null);
});

test("each machine's agents: an address with a machine in front is that machine's", () => {
  const all = [{ address: "t1" }, { address: "vps/t7" }, { address: "lab/t2" }, { address: "t3" }];
  assert.equal(machineOf("vps/t7"), "vps");
  assert.equal(machineOf("t7"), null);
  assert.deepEqual(onMachine(all, null).map((a) => a.address), ["t1", "t3"]);
  assert.deepEqual(onMachine(all, "vps").map((a) => a.address), ["vps/t7"]);
  assert.deepEqual(onMachine(all, "gone"), []);
  assert.deepEqual(onMachine(null, null), []);
});

// A fake exec: `answer(bin, args, opts)` says what each program does.
function fake(answer) {
  const calls = [];
  const exec = async (bin, args, opts) => {
    calls.push({ bin, args, on: opts?.on ?? null, timeout: opts?.timeout });
    return answer(bin, args, opts);
  };
  return { calls, exec };
}
const ok = (stdout = "") => ({ code: 0, stdout, stderr: "" });

test("here, cswap is found by name or where its installers put it, once", async () => {
  const { calls, exec } = fake((bin) => (bin === "/home/me/.local/bin/cswap" ? ok("cswap 1.17.0") : Promise.reject(new Error("not found"))));
  const c = new Cswaps(exec, "/home/me");
  assert.equal(await c.bin(), "/home/me/.local/bin/cswap");
  await c.run(null, ["list", "--json"], 20000);
  assert.deepEqual(calls.map((x) => x.bin), ["cswap", "/home/me/.local/bin/cswap", "/home/me/.local/bin/cswap"]);
  assert.ok(calls.every((x) => x.on === null && x.timeout > 0));
  const none = new Cswaps(fake(() => Promise.reject(new Error("no"))).exec, "/home/me");
  await assert.rejects(none.bin(), { message: "cswap is not installed" });
});

test("on another machine, one shell call there finds cswap, and every call runs there", async () => {
  const { calls, exec } = fake((bin, args) => (bin === "sh" ? ok("/home/far/.local/bin/cswap\n") : ok(`ran ${args.join(" ")}`)));
  const c = new Cswaps(exec, "/home/me");
  const r = await c.run("vps", ["list", "--json"], 20000);
  assert.equal(r.stdout, "ran list --json");
  await c.run("vps", ["refresh"], 90000);
  assert.deepEqual(calls.map((x) => [x.bin, x.on, x.timeout]), [
    ["sh", "vps", FIND_MS],
    ["/home/far/.local/bin/cswap", "vps", 20000],
    ["/home/far/.local/bin/cswap", "vps", 90000],
  ]);
  // Its own home, not this computer's: the shell finds it there.
  assert.match(calls[0].args[1], /\$HOME\/\.local\/bin\/cswap/);
  assert.doesNotMatch(calls[0].args[1], /\/home\/me/);
});

test("a machine without cswap says so, and is asked again next time", async () => {
  let installed = false;
  const { calls, exec } = fake((bin) => (bin === "sh" ? (installed ? ok("/usr/bin/cswap\n") : { code: 127, stdout: "", stderr: "" }) : ok("[]")));
  const c = new Cswaps(exec, "/home/me");
  await assert.rejects(c.run("vps", ["list", "--json"], 20000), { message: "cswap is not installed on vps" });
  installed = true;
  assert.equal((await c.run("vps", ["list", "--json"], 20000)).stdout, "[]");
  assert.equal(calls.filter((x) => x.bin === "sh").length, 2);
});

test("a machine that cannot be reached says why in one line", async () => {
  const unreachable = fake(() => Promise.reject(new Error("herdr-core: connect failed\nError: ssh: connect to host vps: No route to host")));
  await assert.rejects(new Cswaps(unreachable.exec, "/h").run("vps", ["list", "--json"], 20000),
    { message: "vps cannot be reached: ssh: connect to host vps: No route to host" });
  // herdr already knows it is off.
  await assert.rejects(new Cswaps(unreachable.exec, "/h", (m) => m === "vps").run("vps", ["list", "--json"], 20000),
    { message: "vps is off or out of reach" });
});

test("a call that runs out its time says so, here and there", async (t) => {
  let now = 1_000_000;
  t.mock.method(Date, "now", () => now);
  const slow = fake((bin, _args, opts) => {
    if (bin === "sh") return ok("/usr/bin/cswap\n");
    now += opts.timeout;
    return Promise.reject(new Error("timed out"));
  });
  const c = new Cswaps(slow.exec, "/h");
  await assert.rejects(c.run("vps", ["refresh"], 90000), { message: "no answer from vps in 90 s" });
  c.bins.set("", "cswap");
  await assert.rejects(c.run(null, ["refresh"], 90000), { message: "no answer in 90 s" });
  // A quick failure here keeps its own words.
  const quick = new Cswaps(fake(() => Promise.reject(new Error("timed out"))).exec, "/h");
  quick.bins.set("", "cswap");
  await assert.rejects(quick.run(null, ["refresh"], 90000), { message: "timed out" });
});

test("every program starts through `start`, for the footer's own accounting", async () => {
  const { exec } = fake((bin) => (bin === "sh" ? ok("/usr/bin/cswap\n") : ok("{}")));
  const started = [];
  const start = (f) => { started.push(1); return f(); };
  await new Cswaps(exec, "/h").run("vps", ["herdr", "sleep-policy", "--json"], 20000, start);
  assert.equal(started.length, 2);
});

test("the shell lookup finds cswap in that machine's home when its PATH lacks it", () => {
  const home = mkdtempSync(join(tmpdir(), "cswap-find-"));
  try {
    const env = { HOME: home, PATH: "/usr/bin:/bin" };
    assert.equal(spawnSync("sh", ["-c", FIND], { env }).status, 127);
    mkdirSync(join(home, ".cargo/bin"), { recursive: true });
    writeFileSync(join(home, ".cargo/bin/cswap"), "#!/bin/sh\n");
    chmodSync(join(home, ".cargo/bin/cswap"), 0o755);
    assert.equal(execFileSync("sh", ["-c", FIND], { env, encoding: "utf8" }), `${home}/.cargo/bin/cswap\n`);
    // ~/.local/bin comes before ~/.cargo/bin, as the installers' order.
    mkdirSync(join(home, ".local/bin"), { recursive: true });
    writeFileSync(join(home, ".local/bin/cswap"), "#!/bin/sh\n");
    chmodSync(join(home, ".local/bin/cswap"), 0o755);
    assert.equal(execFileSync("sh", ["-c", FIND], { env, encoding: "utf8" }), `${home}/.local/bin/cswap\n`);
    // A file that is not a program is not cswap.
    chmodSync(join(home, ".local/bin/cswap"), 0o644);
    assert.equal(execFileSync("sh", ["-c", FIND], { env, encoding: "utf8" }), `${home}/.cargo/bin/cswap\n`);
  } finally {
    rmSync(home, { recursive: true, force: true });
  }
});
