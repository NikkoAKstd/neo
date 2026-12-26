// What does not need VS Code: the protocol, against a fake agent, and the Markdown of the panel.

import assert from "node:assert/strict";
import fs from "node:fs";
import { createRequire } from "node:module";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const require = createRequire(import.meta.url);
const { Agent, slice } = require("../out/agent.js");
const markdown = require("../media/markdown.js");
const fake = fileURLToPath(new URL("fake-agent.mjs", import.meta.url));

function open(args = [], editor = {}) {
  const cwd = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "neo-vscode-")));
  const seen = { updates: [], output: "", ended: undefined, log: "" };
  const agent = new Agent({ command: process.execPath, args: [fake, ...args], cwd }, {
    readFile: async (p) => fs.readFileSync(p, "utf8"),
    writeFile: async (p, t) => fs.writeFileSync(p, t),
    permission: async (_s, _c, options) => options[0].optionId,
    ask: async (_s, q) => (q.choices.length ? q.choices.join(", ") : undefined),
    update: (_s, u) => seen.updates.push(u),
    output: (_t, text) => (seen.output += text),
    log: (t) => (seen.log += t),
    ended: (why) => (seen.ended = why),
    ...editor,
  });
  return { agent, cwd, seen };
}

test("files, permission and terminal go through the editor", async () => {
  const { agent, cwd, seen } = open();
  fs.writeFileSync(path.join(cwd, "a.txt"), "un\ndeux\ntrois\n");
  await agent.start("1");
  assert.equal(agent.capabilities.loadSession, true);
  const { sessionId } = await agent.request("session/new", { cwd, mcpServers: [] });
  const r = await agent.request("session/prompt", { sessionId, prompt: [{ type: "text", text: "go" }] });
  assert.equal(r.stopReason, "end_turn");
  assert.deepEqual(r.got.read, { content: "deux\n" });
  assert.deepEqual(r.got.permission, { outcome: { outcome: "selected", optionId: "yes" } });
  assert.equal(fs.readFileSync(path.join(cwd, "a.txt"), "utf8"), "écrit\n");
  assert.equal(r.got.exit.exitCode, 3);
  assert.equal(r.got.output.output, "é1\né2\n");
  assert.equal(seen.output, "é1\né2\n");
  assert.equal(seen.updates[0].content.text, "héé");
  // Outside the folder, and what this editor does not know.
  assert.equal(r.got.outside.code, -32602);
  assert.equal(r.got.above.code, -32602);
  assert.equal(r.got.unknown.code, -32601);
  // Questions of neo are announced, answered or skipped.
  assert.equal(r.got.client._meta.neo.ask, true);
  assert.deepEqual(r.got.answered, { answer: "a, b" });
  assert.deepEqual(r.got.skipped, { outcome: "cancelled" });
  agent.stop();
});

test("an agent that dies says why, and what waited fails", async () => {
  const { agent, cwd, seen } = open(["--die"]);
  await agent.start("1");
  await assert.rejects(agent.request("session/new", { cwd, mcpServers: [] }), /the key is missing/);
  assert.equal(seen.ended, "the key is missing");
});

test("a command that does not exist is told by its name", async () => {
  const { seen } = open();
  const agent = new Agent({ command: "neo-nowhere", args: [], cwd: os.tmpdir() }, { log() {}, ended: (w) => (seen.ended = w) });
  await assert.rejects(agent.start("1"), /`neo-nowhere` was not found/);
  assert.match(seen.ended, /was not found/);
});

test("a part of a file", () => {
  assert.equal(slice("a\nb\nc\n", 2, 1), "b\n");
  assert.equal(slice("a\nb\nc", 3), "c");
  assert.equal(slice("a\n", 9, 2), "");
});

// Just enough of a DOM to read the result.
const doc = {
  createTextNode: (t) => ({ html: escape(t) }),
  createDocumentFragment: () => node(""),
  createElement: (tag) => node(tag),
};
const escape = (t) => t.replace(/&/g, "&amp;").replace(/</g, "&lt;");
function node(tag) {
  const kids = [];
  return {
    dataset: {},
    append: (...n) => kids.push(...n.filter((x) => x !== "")),
    appendChild(n) { kids.push(n); return n; },
    set textContent(t) { kids.splice(0, kids.length, t); },
    get html() {
      const inner = kids.map((k) => (typeof k === "string" ? escape(k) : k.html)).join("");
      return tag ? `<${tag}>${inner}</${tag}>` : inner;
    },
  };
}
const html = (t) => markdown(doc, t).html;

test("the Markdown of an answer", () => {
  assert.equal(html("a **b** `c*d*` *e*"), "<p>a <strong>b</strong> <code>c*d*</code> <em>e</em></p>");
  assert.equal(html("# T\n\ntexte\nsuite"), "<h2>T</h2><p>texte\nsuite</p>");
  assert.equal(html("```js\nlet a = '<b>';\n\n# x\n```\nfin"), "<pre><code>let a = '&lt;b>';\n\n# x</code></pre><p>fin</p>");
  assert.equal(html("- a\n  - b\n- c"), "<ul><li>a<ul><li>b</li></ul></li><li>c</li></ul>");
  assert.equal(html("1. a\n\n2. b"), "<ol><li>a</li><li>b</li></ol>");
  assert.equal(html("|a|b|\n|-|-|\n|1|2|"), "<table><tr><th>a</th><th>b</th></tr><tr><td>1</td><td>2</td></tr></table>");
  assert.equal(html("> a\n> b"), "<blockquote><p>a\nb</p></blockquote>");
  assert.equal(html("---"), "<hr></hr>");
  // An unfinished block, as it streams.
  assert.equal(html("```\nx"), "<pre><code>x</code></pre>");
  assert.equal(html("snake_case_name et 2 * 3 * 4"), "<p>snake_case_name et 2 * 3 * 4</p>");
});

test("nothing of the model is read as HTML, and only web links leave", () => {
  assert.equal(html("<img src=x onerror=alert(1)>"), "<p>&lt;img src=x onerror=alert(1)></p>");
  assert.equal(html("[a](javascript:alert(1))").includes("<a>"), false);
  assert.equal(html("[a](command:x)"), "<p>a</p>");
  assert.equal(html("[a](src/x.rs:12)"), "<p><a>a</a></p>");
});
