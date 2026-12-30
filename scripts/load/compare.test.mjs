import assert from "node:assert/strict";
import { test } from "node:test";
import { parse, regressions, table } from "./compare.mjs";

const run = (more) => ({
  scenario: "chat", users: 10, slots: 2, failed: 0, memory_mib: 100,
  queued_ms: { p50: 900, p95: 1000, p99: 1000 }, ...more,
});

test("the same results are not a regression, nor is a little noise", () => {
  assert.deepEqual(regressions([run()], [run()]), []);
  assert.deepEqual(regressions([run({ queued_ms: { p95: 1700 }, memory_mib: 130 })], [run()]), []);
});

test("a longer wait, more memory, failures and a missing scenario are", () => {
  const worse = run({ queued_ms: { p95: 2000 }, memory_mib: 200, failed: 3 });
  const bad = regressions([worse], [run()]);
  assert.equal(bad.length, 3, bad.join("\n"));
  assert.match(bad[0], /queued_ms.p95 2000, baseline 1000, limit 1800/);
  assert.match(regressions([], [run()])[0], /not measured/);
  assert.match(regressions([run({ queued_ms: undefined })], [run()])[0], /queued_ms.p95 undefined/);
});

test("failures made on purpose are not a regression", () => {
  const cut = (failed) => run({ scenario: "postgres_cuts", failed });
  assert.deepEqual(regressions([cut(2)], [cut(0)]), []);
});

test("results are read line by line and shown as a table", () => {
  const text = `${JSON.stringify(run())}\n\n`;
  assert.match(table(parse(text)), /\| chat \| 10 \| 2 \| 0 \| 900 \/ 1000 \/ 1000 \|/);
});
