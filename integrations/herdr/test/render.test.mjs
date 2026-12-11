// herdr runs a cx.spawn body at once, inside the call that spawned it. The
// agents list spawns its jobs from render, and a redraw asked for during
// render throws ("cx.notify() is not allowed during the render phase"). That
// is how every sidebar switch died before its cswap command started. So a
// spawned body redraws only after its first await.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";

const MODS = new URL("../mods/", import.meta.url).pathname;

// Code without comments and strings, so a comment that names cx.notify() or a
// paren inside a string does not count.
function code(src) {
  return src
    .replace(/\/\*[\s\S]*?\*\//g, " ")
    .replace(/\/\/[^\n]*/g, " ")
    .replace(/`(?:\\.|[^`\\])*`|"(?:\\.|[^"\\\n])*"|'(?:\\.|[^'\\\n])*'/g, '""');
}

// Each cx.spawn( … ) call's argument text, with its line.
function spawns(src) {
  const out = [];
  const re = /cx\.spawn\(/g;
  let m;
  while ((m = re.exec(src))) {
    let depth = 1;
    let j = m.index + m[0].length;
    while (depth && j < src.length) {
      if (src[j] === "(") depth += 1;
      else if (src[j] === ")") depth -= 1;
      j += 1;
    }
    out.push({ line: src.slice(0, m.index).split("\n").length, body: src.slice(m.index + m[0].length, j) });
  }
  return out;
}

const REDRAW = /\bcx\.(notify|new)\(|\.set_props\(/;

test("no spawned job redraws before its first await", () => {
  const bad = [];
  for (const mod of readdirSync(MODS)) {
    for (const file of readdirSync(join(MODS, mod)).filter((f) => f.endsWith(".js"))) {
      const src = code(readFileSync(join(MODS, mod, file), "utf8"));
      for (const { line, body } of spawns(src)) {
        const at = body.search(/\bawait\b/);
        const before = at < 0 ? body : body.slice(0, at);
        if (REDRAW.test(before)) bad.push(`${mod}/${file}:${line}`);
      }
    }
  }
  assert.deepEqual(bad, []);
});

test("a job taken from render leaves render before its handler runs", () => {
  const src = code(readFileSync(join(MODS, "cswap-agents", "main.js"), "utf8"));
  const take = spawns(src.slice(src.indexOf("takeJob(key, seenProp")))[0].body;
  const leave = take.search(/await cx\.sleep\(/);
  const handler = take.search(/await handler\(/);
  assert.ok(leave >= 0, "takeJob awaits cx.sleep");
  assert.ok(leave < handler, "takeJob leaves render before the handler");
});

test("the scan sees a redraw before the first await", () => {
  const src = code("cx.spawn(async (cx) => { cx.notify(); await x(); })\ncx.spawn(async (cx) => { await x(); cx.notify(); })");
  const found = spawns(src).filter(({ body }) => REDRAW.test(body.slice(0, Math.max(0, body.search(/\bawait\b/)) || body.length)));
  assert.equal(found.length, 1);
  assert.equal(found[0].line, 1);
});
