// Lecture des comptes rendus par security-tests.mjs, sans rien compiler : `node --test scripts/security-tests.test.mjs`.
import assert from "node:assert/strict";
import { test } from "node:test";
import { outcomes, verdict } from "./security-tests.mjs";

const suite = (name, ...cases) => `<testsuite name="${name}" tests="${cases.length}">${cases.join("\n")}</testsuite>`;
const report = (...suites) => `<?xml version="1.0" encoding="UTF-8"?>\n<testsuites name="nextest-run">${suites.join("\n")}</testsuites>`;
const ok = (name, err = "") => `<testcase name="${name}" classname="x" time="0.012">${err && `<system-err>${err}</system-err>`}</testcase>`;
const bare = (name) => `<testcase name="${name}" classname="x" time="0.012"/>`;
const ko = (name) => `<testcase name="${name}" classname="x" time="0.012"><failure type="test failure">thread panicked</failure></testcase>`;
const row = (crate, file, name, set = "fast") => ({ crate, file, test: name, set });

test("a test is found by its crate, its file and its name, whatever its module", () => {
  const xml = report(suite("neo-tools::sandbox", ok("linux::nothing_leaves")), suite("neo-server", bare("rest::tests::no_route_is_open")));
  const wanted = [row("tools", "sandbox", "nothing_leaves"), row("server", "src/rest/mod", "no_route_is_open")];
  assert.deepEqual(verdict(wanted, [xml]), { passed: 2, problems: [] });
  const elsewhere = [row("server", "sandbox", "nothing_leaves"), row("tools", "sandbox", "leaves")];
  assert.equal(verdict(elsewhere, [xml]).problems.length, 2, "same name in another crate, or the end of a name");
});

test("a test that failed once has failed, whatever the other report says", () => {
  const good = report(suite("neo-tools::ssrf", ok("private_addresses")));
  const bad = report(suite("neo-tools::ssrf", ko("private_addresses"), ok("other")));
  for (const reports of [[good, bad], [bad, good]]) {
    assert.deepEqual(verdict([row("tools", "ssrf", "private_addresses")], reports).problems, ["tools/ssrf::private_addresses (fast): failed"]);
  }
});

test("a test that did not run, or skipped itself, is not a test that passed", () => {
  const xml = report(suite("neo-tools::sandbox", ok("nothing_leaves", "SKIP: this machine has no namespaces\n")));
  assert.deepEqual(verdict([row("tools", "sandbox", "nothing_leaves")], [xml]).problems, ["tools/sandbox::nothing_leaves (fast): skipped itself"]);
  assert.deepEqual(verdict([row("tools", "sandbox", "gone")], [xml]).problems, ["tools/sandbox::gone (fast): did not run"]);
  // La seconde série, où rien ne manque, l'a vraiment lancé.
  const equipped = report(suite("neo-tools::sandbox", ok("nothing_leaves")));
  for (const reports of [[xml, equipped], [equipped, xml]]) assert.equal(verdict([row("tools", "sandbox", "nothing_leaves")], reports).passed, 1);
});

test("the cases of a suite stay with it", () => {
  const xml = report(suite("neo-a::one", bare("x::t"), ko("x::u")), suite("neo-b::two", ok("x::t", "SKIP: no")));
  assert.deepEqual([...outcomes([xml])], [["neo-a::one::x::t", "passed"], ["neo-a::one::x::u", "failed"], ["neo-b::two::x::t", "skipped"]]);
});
