// An agent that asks the editor for one thing of each kind, and gives back what it got.

import fs from "node:fs";
import readline from "node:readline";

const waiting = new Map();
let next = 0;
const send = (m) => process.stdout.write(`${JSON.stringify({ jsonrpc: "2.0", ...m })}\n`);
const ask = (method, params) =>
  new Promise((ok) => {
    waiting.set(++next, ok);
    send({ id: next, method, params });
  });

async function prompt({ sessionId }, cwd) {
  const file = `${cwd}/a.txt`;
  const got = {};
  // A character cut in two by the pipe.
  const line = Buffer.from(`${JSON.stringify({ jsonrpc: "2.0", method: "session/update", params: { sessionId, update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "héé" } } } })}\n`);
  const cut = line.indexOf(0xc3) + 1;
  fs.writeSync(1, line.subarray(0, cut));
  await new Promise((ok) => setTimeout(ok, 30));
  fs.writeSync(1, line.subarray(cut));
  got.read = await ask("fs/read_text_file", { sessionId, path: file, line: 2, limit: 1 });
  got.permission = await ask("session/request_permission", { sessionId, toolCall: { toolCallId: "1" }, options: [{ optionId: "yes", name: "Yes", kind: "allow_once" }] });
  await ask("fs/write_text_file", { sessionId, path: file, content: "écrit\n" });
  const { terminalId } = await ask("terminal/create", { sessionId, command: "/bin/sh", args: ["-c", "echo é1; echo é2 >&2; exit 3"], cwd });
  got.exit = await ask("terminal/wait_for_exit", { sessionId, terminalId });
  got.output = await ask("terminal/output", { sessionId, terminalId });
  await ask("terminal/release", { sessionId, terminalId });
  got.outside = await ask("fs/read_text_file", { sessionId, path: "/etc/passwd" });
  got.above = await ask("fs/write_text_file", { sessionId, path: `${cwd}/../x`, content: "" });
  got.unknown = await ask("fs/other", {});
  got.client = client;
  got.answered = await ask("_neo/ask", { sessionId, question: "Which ones?", choices: ["a", "b"], multiSelect: true });
  got.skipped = await ask("_neo/ask", { sessionId, question: "And then?", choices: [], multiSelect: false });
  return { stopReason: "end_turn", got };
}

let cwd, client;
readline.createInterface({ input: process.stdin }).on("line", async (l) => {
  const m = JSON.parse(l);
  if (!m.method) {
    waiting.get(m.id)(m.error ?? m.result);
  } else if (m.method === "initialize") {
    client = m.params.clientCapabilities;
    send({ id: m.id, result: { protocolVersion: 1, agentCapabilities: { loadSession: true } } });
  } else if (process.argv.includes("--die")) {
    process.stderr.write("starting\nthe key is missing\n");
    process.exit(1);
  } else if (m.method === "session/new") {
    cwd = m.params.cwd;
    send({ id: m.id, result: { sessionId: "s1" } });
  } else if (m.method === "session/prompt") {
    send({ id: m.id, result: await prompt(m.params, cwd) });
  }
});
