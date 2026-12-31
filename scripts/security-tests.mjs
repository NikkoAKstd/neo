#!/usr/bin/env node
// The security tests named by the matrix of docs/contributing/security-tests.md, which is their only list.
//
//   node scripts/security-tests.mjs --check       every test of the matrix exists, both languages list the same ones
//   node scripts/security-tests.mjs --run fast    runs the fast subset
//   node scripts/security-tests.mjs --run all     runs all of them (scheduled, before a release)
//   node scripts/security-tests.mjs --results FILE...  runs nothing: reads what became of them in the JUnit reports of
//                                                 cargo-nextest (ci.yml, whose other jobs have just run them all)
//
// A row of the matrix is `| threat | what is checked | `crate/file::test` | fast or slow |`; `file` is a file of
// `crates/<crate>/tests/`, or `src/<path>` for a unit test.
import { spawnSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const PAGES = ["docs/contributing/security-tests.md", "docs/fr/contributing/security-tests.md"];

function rows(page) {
  const out = [];
  for (const line of readFileSync(join(root, page), "utf8").split("\n")) {
    if (!line.startsWith("|")) continue;
    const cells = line.split("|").slice(1, -1).map((c) => c.trim());
    const set = cells.at(-1);
    if (set !== "fast" && set !== "slow") continue;
    for (const [, crate, file, test] of cells.at(-2).matchAll(/`([a-z]+)\/([\w./-]+)::(\w+)`/g)) {
      out.push({ crate, file, test, set });
    }
  }
  return out;
}

const source = (r) => join(root, "crates", r.crate, r.file.startsWith("src/") ? `${r.file}.rs` : `tests/${r.file}.rs`);
const id = (r) => `${r.crate}/${r.file}::${r.test} (${r.set})`;

function check() {
  const errors = [];
  const [en, fr] = PAGES.map(rows);
  if (en.length < 30) errors.push(`${PAGES[0]}: only ${en.length} tests were read: has the table changed?`);
  for (const r of en) {
    const path = source(r);
    if (!existsSync(path)) errors.push(`${id(r)}: ${path} does not exist`);
    else if (!new RegExp(`fn ${r.test}\\(`).test(readFileSync(path, "utf8")))
      errors.push(`${id(r)}: no such test (renamed, removed?): the threat is not covered any more`);
  }
  const lists = [en, fr].map((l) => l.map(id));
  for (const t of lists[0]) if (!lists[1].includes(t)) errors.push(`${PAGES[1]}: ${t} is missing`);
  for (const t of lists[1]) if (!lists[0].includes(t)) errors.push(`${PAGES[0]}: ${t} is missing`);
  for (const e of errors) console.error(e);
  if (errors.length) process.exit(1);
  console.log(`security tests: ${en.length} tests in the matrix, all there`);
}

function run(set) {
  const wanted = rows(PAGES[0]).filter((r) => set === "all" || r.set === set);
  const byCrate = new Map();
  for (const r of wanted) {
    const c = byCrate.get(r.crate) ?? { tests: new Set(), files: new Set(), lib: new Set() };
    if (r.file.startsWith("src/")) c.lib.add(r.test);
    else {
      c.files.add(r.file);
      c.tests.add(r.test);
    }
    byCrate.set(r.crate, c);
  }
  const failed = [];
  let passed = 0;
  const cargo = (args, names) => {
    const all = ["test", ...args, "--no-fail-fast", "--", ...names];
    console.log(`cargo ${all.join(" ")}`);
    const r = spawnSync("cargo", all, { cwd: root, encoding: "utf8", maxBuffer: 1 << 28, stdio: ["ignore", "pipe", "inherit"] });
    process.stdout.write(r.stdout);
    // What ran is counted: a filter that matches nothing would pass without a word.
    for (const n of names) {
      if (new RegExp(`^test (\\S+::)?${n} \\.\\.\\. ok$`, "m").test(r.stdout)) passed += 1;
      else failed.push(n);
    }
  };
  for (const [crate, c] of byCrate) {
    const p = ["-p", `neo-${crate}`];
    if (c.files.size) cargo([...p, ...[...c.files].flatMap((f) => ["--test", f])], [...c.tests]);
    if (c.lib.size) cargo([...p, "--lib"], [...c.lib]);
  }
  for (const n of failed) console.error(`security test failed, or did not run: ${n}`);
  console.log(`security tests (${set}): ${passed} passed, ${failed.length} failed`);
  if (failed.length || !passed) process.exit(1);
}

/** What became of each test of the reports, by `<binary>::<test>`: "failed" if it failed once, "passed" if it really ran. */
export function outcomes(reports) {
  const out = new Map();
  for (const xml of reports) {
    for (const [, suite, cases] of xml.matchAll(/<testsuite name="([^"]+)"[^>]*>([\s\S]*?)<\/testsuite>/g)) {
      for (const [, name, body = ""] of cases.matchAll(/<testcase name="([^"]+)"[^>]*?(?:\/>|>([\s\S]*?)<\/testcase>)/g)) {
        const id = `${suite}::${name}`;
        // A test that lacked something passes after saying so (neo_testkit::skip): it proves nothing.
        const now = /<(failure|error)\b/.test(body) ? "failed" : /<skipped\b|^(?:.*>)?SKIP: /m.test(body) ? "skipped" : "passed";
        const before = out.get(id);
        if (!before || now === "failed" || (now === "passed" && before === "skipped")) out.set(id, now);
      }
    }
  }
  return out;
}

/** The tests of the matrix that did not pass in these reports. */
export function verdict(wanted, reports) {
  const all = outcomes(reports);
  const problems = [];
  let passed = 0;
  for (const r of wanted) {
    const unit = r.file.startsWith("src/");
    const suite = unit ? `neo-${r.crate}` : `neo-${r.crate}::${r.file.split("/").at(-1)}`;
    // The path of the modules is not in the matrix. Several tests of the same name must all pass.
    const mine = [...all].filter(([id]) => id.startsWith(`${suite}::`) && id.endsWith(`::${r.test}`)).map(([, o]) => o);
    if (mine.includes("failed")) problems.push(`${id(r)}: failed`);
    else if (mine.length && !mine.includes("skipped")) passed += 1;
    else problems.push(`${id(r)}: ${mine.length ? "skipped itself" : "did not run"}`);
  }
  return { passed, problems };
}

function results(files) {
  const { passed, problems } = verdict(rows(PAGES[0]), files.map((f) => readFileSync(f, "utf8")));
  for (const p of problems) console.error(`security test ${p}`);
  console.log(`security tests: ${passed} passed, ${problems.length} failed or did not run`);
  if (problems.length || !passed) process.exit(1);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [mode, ...rest] = process.argv.slice(2);
  if (mode === "--check") check();
  else if (mode === "--run" && (rest[0] === "fast" || rest[0] === "all")) run(rest[0]);
  else if (mode === "--results" && rest.length) results(rest);
  else {
    console.error("usage: security-tests.mjs --check | --run fast|all | --results FILE...");
    process.exit(2);
  }
}
