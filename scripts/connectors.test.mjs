// Tests du tableau et du masque de connectors.mjs, sans rien compiler : `node --test scripts/connectors.test.mjs`.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { mask, PROVIDERS, rowsOf, table } from "./connectors.mjs";

const row = (provider, coverage, result, more = {}) => ({ provider, coverage, scenario: "answer", result, why: "", simulated: [], calls: [], ...more });

test("the three coverages stay apart, and what did not run never looks passed", () => {
  const t = table([
    row("slack", "mocked", "passed"),
    row("slack", "contract", "passed"),
    row("slack", "contract", "skipped", { scenario: "token revoked", why: "not asked" }),
    row("slack", "live", "skipped", { scenario: "all", why: "not set: NEO_LIVE_SLACK_TEAM" }),
    row("teams", "live", "passed", { simulated: ["message"] }),
  ]);
  assert.match(t, /\| Slack \| ✅ 1 passed \| ✅ 1 passed, 1 not run \| ⚪ not run \|/);
  assert.match(t, /\| Microsoft Teams \| ⚠️ no result \| ⚠️ no result \| ✅ 1 passed \|/);
  assert.match(t, /Slack, live, not run: all \(not set: NEO_LIVE_SLACK_TEAM\)/);
  assert.match(t, /person simulated: Microsoft Teams answer/);
});

test("a failure names the provider, the scenario, the step and the ids of the calls", () => {
  const calls = [{ method: "chat.postMessage", status: 200, error: "missing_scope", id: "abc|1", provoked: false }];
  const t = table([row("slack", "live", "failed", { why: "never came: the answer", calls })]);
  assert.match(t, /❌ 1 failed, 0 passed/);
  assert.match(t, /\| Slack, live \| answer \| never came: the answer \| chat.postMessage 200 missing_scope id abc&#124;1 \|/);
});

test("a secret never reaches the screen", () => {
  const env = { NEO_LIVE_SLACK_BOT_TOKEN: "xoxb-1-abcdef", NEO_LIVE_SLACK_TEAM: "T0123456", PATH: "/usr/bin" };
  const { text, seen } = mask("Bearer xoxb-1-abcdef in T0123456", env);
  assert.equal(text, "Bearer [NEO_LIVE_SLACK_BOT_TOKEN] in T0123456");
  assert.deepEqual(seen, ["NEO_LIVE_SLACK_BOT_TOKEN"]);
});

test("the tests of cargo are read one by one, even with output in between", () => {
  const rows = rowsOf("running 3 tests\ntest a ... ok\ntest b::c ... neo-server: slack: connected\nFAILED\ntest d ... ignored\n", "slack");
  assert.deepEqual(rows.map((r) => [r.scenario, r.result]), [["a", "passed"], ["b::c", "failed"], ["d", "skipped"]]);
});

test("the names of the settings are those the tests read, the workflow gives and the pages explain", () => {
  const at = (f) => readFileSync(new URL(`../${f}`, import.meta.url), "utf8");
  for (const [name, { needs }] of Object.entries(PROVIDERS)) {
    const source = at(`crates/server/tests/connectors/${name}.rs`);
    const list = source.slice(source.indexOf("let needed = ["), source.indexOf("];", source.indexOf("let needed = [")));
    assert.deepEqual([...list.matchAll(/"(NEO_LIVE_\w+)"/g)].map((m) => m[1]), needs, name);
    for (const f of [".github/workflows/connectors.yml", "docs/contributing/connector-tests.md", "docs/fr/contributing/connector-tests.md"]) {
      for (const n of needs) assert.ok(at(f).includes(n), `${n} in ${f}`);
    }
  }
});
