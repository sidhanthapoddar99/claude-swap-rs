// The Add a machine panel: what it reads of an ssh config, which `ssh -G` it
// asks, and what it draws, with stand-ins for herdr and its elements. Made-up
// hosts, and nothing connects.
import { test } from "node:test";
import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { groupsOf, parseConfig, settingsOf, sshArgs, wordsOf } from "../mods/cswap-machine-add/ssh.js";

class Element {
  constructor() { this.kids = []; }
  id(v) { this.key = v; return this; }
  child(x) { this.kids.push(x); return this; }
  children(xs) { this.kids.push(...xs); return this; }
  when(on, f) { return on ? f(this) : this; }
  on_click(f) { this.clicked = f; return this; }
}
const element = () => {
  const el = new Proxy(new Element(), { get: (o, k) => (k in o || typeof k === "symbol" ? o[k] : k === "then" ? undefined : () => el) });
  return el;
};
const H = (globalThis.addStandIn = { element, View: class {}, files: {}, machines: [], did: [], ssh: () => ({ code: 0, stdout: "", stderr: "" }), added: () => ({ code: 0, stdout: "{}", stderr: "" }) });
const exportsOf = (all) => `const H = globalThis.addStandIn;\n${Object.entries(all).map(([k, v]) => `export const ${k} = ${v};`).join("\n")}`;
const el = "() => H.element()";
const sources = {
  herdr: exportsOf({
    home: "() => '/home/me'", props: "() => ({ overlay: 'o1' })", closeOverlay: "() => null",
    theme: "() => new Proxy({}, { get: () => '#101010' })",
    readTextFile: "(f) => (f in H.files ? Promise.resolve(H.files[f]) : Promise.reject(new Error('no file')))",
    exec: "(bin, args) => { H.did.push([bin, ...args]); return Promise.resolve(bin === 'ssh' ? H.ssh(args) : { code: 1, stdout: '', stderr: '' }); }",
    hc: "(args) => { if (args[1] === 'ls') return Promise.resolve({ code: 0, stdout: JSON.stringify({ machines: H.machines }), stderr: '' }); H.did.push(['hc', ...args]); return Promise.resolve(H.added(args)); }",
  }),
  "gpui-kit": exportsOf({ div: el, svg: el, View: "H.View" }),
  "gpui-base": exportsOf({
    h_flex: el, v_flex: el, Input: "{ new: () => H.element() }", TextView: "{ html: (_id, text) => H.element().child(text) }",
    InputState: "{ new: () => ({ on() {}, focus() {}, value: () => '', set_value() {} }) }",
  }),
};
registerHooks({
  resolve: (name, ctx, next) => (name in sources ? { url: `standin:${name}`, shortCircuit: true } : next(name, ctx)),
  load: (url, ctx, next) => (url.startsWith("standin:") ? { format: "module", source: sources[url.slice(8)], shortCircuit: true } : next(url, ctx)),
});
const { default: MachineAdd } = await import("../mods/cswap-machine-add/main.js");

const cx = { spawn: (f) => { f(cx); }, notify() {}, stop_propagation() {}, focus_handle: () => ({}), timer: { after() {}, every() {} } };
const settle = async () => { for (let i = 0; i < 12; i++) await new Promise(setImmediate); };
function* all(node) {
  if (!node || typeof node !== "object") return;
  yield node;
  for (const k of node.kids ?? []) yield* all(k);
}
const texts = (node) => [...all(node)].flatMap((n) => n.kids.filter((k) => typeof k === "string"));
const find = (node, key) => [...all(node)].find((n) => n.key === key);
const machine = (name, over = {}) => ({ name, target: name, via: false, temporary: false, state: "connected", session: null, version: "0.1.23", ...over });

const CONFIG = `Include extra.conf
Host box  attic
  HostName 10.0.0.7
  User me
  IdentityFile ~/.ssh/box
# Host old
Host *
  ServerAliveInterval 30
Host nas
  HostName 10.0.0.9
`;
async function panel({ machines = [], ssh, added } = {}) {
  Object.assign(H, { files: { "/home/me/.ssh/config": CONFIG, "/home/me/.ssh/extra.conf": "Host far\n  HostName far.example\n" }, machines, did: [], ssh: ssh ?? (() => ({ code: 0, stdout: "hostname 10.0.0.7\nuser me\nport 22\nidentityfile /home/me/.ssh/box\n", stderr: "" })), added: added ?? (() => ({ code: 0, stdout: "{}", stderr: "" })) });
  const view = new MachineAdd();
  view.init({}, cx);
  await settle();
  const press = async (key) => { find(view.render(), key).clicked({}, cx); await settle(); };
  return { view, press };
}

test("the config's hosts, with their file, line and text; patterns and comments are none", async () => {
  const files = { "/c": CONFIG, "/x": "Host far\n  HostName far.example\nInclude /c\n" };
  const hosts = await parseConfig("/c", { read: async (f) => files[f] ?? null, include: async () => ["/x", "/none"] });
  assert.deepEqual(hosts.map((h) => h.alias).sort(), ["box", "far", "nas"]);
  const box = hosts.find((h) => h.alias === "box");
  assert.deepEqual([box.aliases, box.hostname, box.user, box.file, box.line], [["attic"], "10.0.0.7", "me", "/c", 2]);
  assert.deepEqual(box.text, ["Host box  attic", "HostName 10.0.0.7", "User me", "IdentityFile ~/.ssh/box"]);
});

test("only plain ssh is ever asked, and always with -G first", () => {
  assert.deepEqual(sshArgs("box"), ["-G", "--", "box"]);
  assert.deepEqual(sshArgs("me@10.0.0.7:2222"), ["-G", "-p", "2222", "--", "me@10.0.0.7"]);
  assert.equal(sshArgs("-oProxyCommand=x"), null);
  assert.equal(sshArgs("box; rm x"), null);
  assert.deepEqual(sshArgs("ssh -F '/a b/config' box", true), ["-G", "-F", "/a b/config", "box"]);
  for (const other of ["fly ssh console -a app", "ssh box; rm x", "ssh $(x) box", 'ssh "`x`" box', "ssh 'box", "ssh box | cat", "ssh"]) assert.equal(sshArgs(other, true), null, other);
  assert.deepEqual(wordsOf(`a "b c" d''e`), ["a", "b c", "de"]);
});

test("the settings leave out ssh's defaults and name a key file, home as ~", () => {
  const out = "hostname 10.0.0.7\nuser me\nport 2222\nidentitiesonly yes\nidentityfile /home/me/.ssh/box\nproxyjump none\nforwardagent no\nstricthostkeychecking true\nserveraliveinterval 30\nciphers x,y\nuserknownhostsfile /home/me/.ssh/known_hosts /home/me/.ssh/known_hosts2\n";
  assert.deepEqual(settingsOf(out, "/home/me"), [["Address", "10.0.0.7"], ["User", "me"], ["Port", "2222"], ["Key file", "~/.ssh/box"], ["Only this key", "yes"], ["Keep-alive", "every 30 s"]]);
  assert.deepEqual(settingsOf("identityfile ~/.ssh/id_rsa\nidentityfile ~/.ssh/id_ed25519\n"), [["Key file", "your default keys in ~/.ssh"]]);
  assert.deepEqual(settingsOf(undefined), []);
});

test("three groups: the config's hosts, the temporary machines, and the added ones", async () => {
  assert.deepEqual(groupsOf(null), { added: [], temporary: [] });
  const { view } = await panel({ machines: [machine("nas"), machine("sandbox", { temporary: true, via: true, target: "ssh -F /tmp/x box" })] });
  const shown = texts(view.render());
  const at = (x) => shown.indexOf(x);
  assert.ok(at("From your ssh config") < at("far") && at("far") < at("Temporary"));
  assert.ok(at("Temporary") < at("sandbox") && at("sandbox") < at("Added") && at("Added") < at("nas"));
  assert.equal(shown.filter((x) => x === "nas").length, 2, "its name and its target, once added and not among the hosts");
});

test("a click on a row shows its configuration and adds nothing", async () => {
  const { view, press } = await panel();
  await press("ma-row-h-box");
  const shown = texts(find(view.render(), "ma-details-h-box"));
  assert.ok(["Address", "10.0.0.7", "Key file", "~/.ssh/box", "As written in ~/.ssh/config, line 2", "User me"].every((x) => shown.includes(x)), shown.join("|"));
  assert.deepEqual(H.did, [["ssh", "-G", "--", "box"]]);
  await press("ma-row-h-box");
  assert.equal(find(view.render(), "ma-details-h-box"), undefined);
});

test("a command that is not plain ssh is shown and not run; ssh's own complaint shows", async () => {
  const { view, press } = await panel({ machines: [machine("fly", { temporary: true, via: true, target: "fly ssh console -a app" })], ssh: () => ({ code: 255, stdout: "", stderr: "noise\nbad option on line 3" }) });
  await press("ma-row-m-fly");
  assert.ok(texts(find(view.render(), "ma-details-m-fly")).includes("fly ssh console -a app"));
  assert.deepEqual(H.did, []);
  await press("ma-row-h-box");
  assert.ok(texts(find(view.render(), "ma-details-h-box")).includes("bad option on line 3"));
});

test("Add adds for good, the button in the configuration as a temporary one", async () => {
  const { view, press } = await panel({ added: () => ({ code: 1, stdout: "", stderr: JSON.stringify({ error: { kind: "host_key", message: "new host key" } }) }) });
  await press("ma-add-h-box");
  assert.ok(texts(view.render()).some((x) => x.includes("`hc machine add box`")));
  await press("ma-row-h-far");
  await press("ma-temp-h-far");
  assert.deepEqual(H.did.filter((c) => c[0] === "hc"), [["hc", "machine", "add", "box", "--json"], ["hc", "machine", "add", "far", "--temp", "--json"]]);
  assert.ok(texts(view.render()).some((x) => x.includes("`hc machine add --temp far`")), "what to run in a terminal keeps it temporary");
});
