// What ssh would do for a host, read from its config and from `ssh -G`, which
// prints the settings and connects to nothing. No herdr imports: node tests
// load it, and the reading of files is passed in.

// The hosts a person can pick: named ones, not patterns, from the config and the
// files it includes (ssh stops 16 deep), each with where it stands and its lines
// as written. `read(path)` gives a file's text or null, `include(value)` the
// files that an Include names.
export async function parseConfig(path, { read, include }, hosts = [], depth = 0) {
  let cur = null;
  const lines = ((await read(path)) ?? "").split("\n");
  for (const [i, raw] of lines.entries()) {
    const line = raw.trim();
    const m = line.match(/^([^\s#=]+)\s*=?\s*(.*)$/);
    if (!m) continue;
    const [key, value] = [m[1].toLowerCase(), m[2].trim()];
    if (key === "host" || key === "match") {
      const known = (h) => hosts.some((x) => x.alias === h || x.aliases.includes(h));
      const names = key === "host" ? value.split(/\s+/).filter((h) => h && !/[*?!]/.test(h) && !known(h)) : [];
      cur = names.length ? { alias: names[0], aliases: names.slice(1), hostname: null, user: null, file: path, line: i + 1, text: [line] } : null;
      if (cur) hosts.push(cur);
    } else if (key === "include" && depth < 16) {
      for (const f of await include(value)) await parseConfig(f, { read, include }, hosts, depth + 1);
    } else if (cur) {
      cur.text.push(line);
      if (key === "hostname") cur.hostname ??= value;
      else if (key === "user") cur.user ??= value;
    }
  }
  return hosts;
}

// The words of a command as a shell splits them, or null when it is more than
// words and quotes: such a command is only shown, never worked out.
export function wordsOf(command) {
  const words = [];
  let word = null;
  let quote = null;
  for (let i = 0; i < command.length; i++) {
    const c = command[i];
    if (quote) {
      if (c === quote) quote = null;
      else if (quote === '"' && /[$`\\]/.test(c)) return null;
      else word += c;
    } else if (c === "'" || c === '"') {
      quote = c;
      word ??= "";
    } else if (/\s/.test(c)) {
      if (word !== null) words.push(word);
      word = null;
    } else if (/[$`\\;&|<>(){}*?[\]!#~\n]/.test(c)) return null;
    else word = (word ?? "") + c;
  }
  if (quote) return null;
  if (word !== null) words.push(word);
  return words;
}

// The arguments for `ssh -G` that say how a machine is reached, or null when
// that is not plain ssh. A target is a host, `user@host` or `user@host:port`;
// with `via` it is a whole command, such as `ssh -F file host`.
export function sshArgs(target, via = false) {
  if (via) {
    const words = wordsOf(target);
    return words && /^(.*\/)?ssh$/.test(words[0] ?? "") && words.length > 1 ? ["-G", ...words.slice(1)] : null;
  }
  if (!target || target.startsWith("-") || /\s/.test(target)) return null;
  const port = target.match(/^([^:]+):(\d+)$/);
  return port ? ["-G", "-p", port[2], "--", port[1]] : ["-G", "--", target];
}

// The settings worth a line: its label, and which values are ssh's own default.
const SHOWN = [
  ["hostname", "Address"],
  ["user", "User"],
  ["port", "Port"],
  ["identityfile", "Key file"],
  ["certificatefile", "Certificate"],
  ["identitiesonly", "Only this key", (v) => v === "no"],
  ["identityagent", "Key agent"],
  ["proxyjump", "Goes through"],
  ["proxycommand", "Goes through"],
  ["hostkeyalias", "Known as"],
  ["userknownhostsfile", "Known hosts", (v) => v === "~/.ssh/known_hosts ~/.ssh/known_hosts2"],
  ["stricthostkeychecking", "Host key check", (v) => v === "ask" || v === "true"],
  ["forwardagent", "Forwards your keys", (v) => v === "no"],
  ["localforward", "Local forward"],
  ["remoteforward", "Remote forward"],
  ["dynamicforward", "Dynamic forward"],
  ["remotecommand", "Runs there"],
  ["serveraliveinterval", "Keep-alive", (v) => v === "0"],
  ["compression", "Compression", (v) => v === "no"],
];

// The lines to show from the output of `ssh -G`: [label, value]. A default is
// left out, except the address, user and port. ssh lists every key it would try
// when the config names none.
export function settingsOf(stdout, home) {
  const short = (v) => (home ? v.split(home).join("~") : v);
  const given = new Map();
  for (const line of (stdout ?? "").split("\n")) {
    const m = line.match(/^(\S+) (.+)$/);
    if (!m) continue;
    if (!given.has(m[1])) given.set(m[1], []);
    given.get(m[1]).push(short(m[2].trim()));
  }
  return SHOWN.flatMap(([key, label, usual = () => false]) => {
    const values = (given.get(key) ?? []).filter((v) => v !== "none" && !usual(v));
    if (key === "identityfile" && values.length > 1 && values.every((v) => /^~\/\.ssh\/id_[a-z0-9_]+$/.test(v))) return [[label, "your default keys in ~/.ssh"]];
    return values.map((v) => [label, key === "serveraliveinterval" ? `every ${v} s` : v]);
  });
}

// The machines hc has, in the two groups of the panel.
export function groupsOf(machines) {
  const list = (Array.isArray(machines) ? machines : []).filter((m) => typeof m?.name === "string");
  return { added: list.filter((m) => !m.temporary), temporary: list.filter((m) => m.temporary) };
}
