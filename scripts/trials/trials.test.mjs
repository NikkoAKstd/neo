// Tests des essais, sans réseau ni installation : `node --test scripts/trials/trials.test.mjs`.
import assert from "node:assert/strict";
import { execFile, execFileSync, spawnSync } from "node:child_process";
import { createServer } from "node:http";
import { test } from "node:test";
import { decide, REPLY } from "./fake-model.mjs";
import { table, withPart } from "./report.mjs";

const here = new URL(".", import.meta.url).pathname;
const versions = (list, ...args) => execFileSync(`${here}versions.sh`, args, { env: { ...process.env, GITHUB_OUTPUT: "", TRIAL_RELEASES: list.join("\n") }, encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] });

test("the version to try, and the stable one before it", () => {
  const all = ["v1.20.0-rc.1", "v1.19.0", "v1.19.0-rc.2", "v1.18.0-rc.3", "v1.18.0", "v1.9.0"];
  assert.equal(versions(all), "tag=v1.20.0-rc.1\nprevious=v1.19.0\n");
  assert.equal(versions(all, "v1.19.0"), "tag=v1.19.0\nprevious=v1.18.0\n");
  assert.equal(versions(all, "v1.19.0-rc.2"), "tag=v1.19.0-rc.2\nprevious=v1.18.0\n");
  assert.equal(versions(all, "v1.18.0"), "tag=v1.18.0\nprevious=v1.9.0\n");
  // Une version qui vient de sortir n'a pas encore ses fichiers Mac : la précédente, sauf si on la demande.
  const fresh = ["v1.21.0-rc.1 incomplete", ...all];
  assert.equal(versions(fresh), versions(all));
  assert.match(versions(fresh, "v1.21.0-rc.1"), /^tag=v1\.21\.0-rc\.1\n/);
  assert.throws(() => versions(all, "v3.0.0"));
  assert.throws(() => versions(all, "v1.9.0"));
});

test("a skipped or missing check is never shown as passed", () => {
  const { summary } = table("v1.0.0", "ok\tLinux\tInstall\tdone\nskipped\tLinux\tIsolation\t23,24\nfailed\tMac\tbrew\ta | b", ["Linux", "Mac", "Kubernetes"]);
  assert.match(summary, /\| Linux \| ✅ passed \| 1 \| not checked: Isolation \(23,24\) \|/);
  assert.match(summary, /\| Mac \| ❌ failed \| 0 \| brew: a &#124; b \|/);
  assert.match(summary, /\| Kubernetes \| ⚠️ not run \| 0 \|/);
});

test("the notes of the release keep their text, each part is replaced alone", () => {
  let n = withPart("## New\n\n- a\n", "linux", "one");
  n = withPart(n, "macos", "two");
  n = withPart(n, "linux", "three");
  assert.equal(n.match(/## Tried in real conditions/g).length, 1);
  assert.match(n, /^## New\n\n- a\n/);
  assert.ok(n.includes("three") && n.includes("two") && !n.includes("one"));
});

test("the fake model runs the command it is asked to, once", () => {
  const user = { role: "user", content: "run: id -u" };
  const tools = [{ function: { name: "shell_exec" } }];
  assert.deepEqual(decide({ messages: [user], tools }), { command: "id -u" });
  assert.deepEqual(decide({ messages: [user, { role: "tool", content: "991" }], tools }), { text: "tool said: 991" });
  assert.deepEqual(decide({ messages: [{ role: "user", content: "hello" }] }), { text: REPLY });
});

test("the fake model hands a command to a subagent, which runs it, once", () => {
  const parent = [{ function: { name: "shell_exec" } }, { function: { name: "delegate_task" } }];
  const user = (content) => [{ role: "user", content }];
  assert.deepEqual(decide({ messages: user("delegate: id -u"), tools: parent }), { task: "child-run: id -u" });
  assert.deepEqual(decide({ messages: user("child-run: id -u"), tools: parent.slice(0, 1) }), { command: "id -u" });
  assert.deepEqual(decide({ messages: user("Task « child-run: id -u »: 991"), tools: parent }), { text: "child said: Task « child-run: id -u »: 991" });
});

test("the fake model writes, runs a script and dispatches agents, once", () => {
  const user = (content) => [{ role: "user", content }];
  const tools = ["shell_exec", "write_file", "execute_code", "fan_out"].map((name) => ({ function: { name } }));
  assert.deepEqual(decide({ messages: user("write: a.txt b c"), tools }), { call: ["write_file", { path: "a.txt", content: "b c\n" }] });
  assert.deepEqual(decide({ messages: user("script: a = 1\\nprint(a)"), tools }), { call: ["execute_code", { code: "a = 1\nprint(a)" }] });
  const { call } = decide({ messages: user("matrix: id -u | id -g"), tools });
  assert.equal(call[0], "fan_out");
  assert.deepEqual(call[1].phases[0].items, ["id -u", "id -g"]);
  assert.deepEqual(decide({ messages: user("Report: tool said: 0"), tools }), { text: "the report came back" });
  assert.deepEqual(decide({ messages: user("script: 1"), tools: tools.slice(0, 1) }), { text: "no execute_code tool" });
});

test("nothing is installed on a machine that was not declared throwaway", () => {
  for (const s of ["linux.sh", "kubernetes.sh", "macos.sh"]) {
    const r = spawnSync(`${here}${s}`, ["v1.0.0", "v0.9.0"], { env: { PATH: process.env.PATH, WHERE: "x" }, encoding: "utf8" });
    assert.equal(r.status, 1);
    assert.match(r.stderr, /NEO_THROWAWAY=1/);
  }
});

test("a conversation waits for the tools, not only for the server", async () => {
  let asked = 0;
  const server = createServer((_, res) => {
    const available = ++asked > 2;
    res.end(JSON.stringify({ sessions: { state: "available" }, tools: { available, enabled: true, state: available ? "available" : "unavailable" }, version: "1.0.0" }));
  });
  await new Promise((ok) => server.listen(0, "127.0.0.1", ok));
  const script = `set -- v1.0.0; . ${here}lib.sh; wait_tools "$ORIGIN_ASKED"`;
  const env = { ...process.env, NEO_THROWAWAY: "1", WHERE: "x", ORIGIN_ASKED: `http://127.0.0.1:${server.address().port}` };
  const failed = await new Promise((ok) => execFile("bash", ["-c", script], { env }, ok));
  server.close();
  assert.equal(failed, null);
  assert.equal(asked, 3);
});
