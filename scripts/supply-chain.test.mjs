// node --test scripts/supply-chain.test.mjs : la nomenclature et les règles des paquets npm.
import assert from "node:assert/strict";
import { test } from "node:test";
import { advisoriesOf, problems, refused } from "./check-npm.mjs";
import { crates, lockSums, npmPackages, sbom } from "./sbom.mjs";

const pkg = (id, extra = {}) => ({ id, name: id, version: "1.0.0", license: "MIT/Apache-2.0", source: "registry", targets: [{ kind: ["lib"] }], ...extra });
const dep = (pkg, kind = null) => ({ pkg, dep_kinds: [{ kind }] });

test("only what the shipped programs are made of is listed, and what only builds them is said so", () => {
  const meta = {
    packages: [
      pkg("app", { source: null }),
      pkg("tests", { source: null }),
      pkg("linked"),
      pkg("deep"),
      pkg("derive", { targets: [{ kind: ["proc-macro"] }] }),
      pkg("syn"),
      pkg("cc"),
      pkg("dev-only"),
    ],
    resolve: {
      nodes: [
        { id: "app", deps: [dep("linked"), dep("derive"), dep("cc", "build"), dep("dev-only", "dev")] },
        { id: "tests", deps: [dep("dev-only")] },
        { id: "linked", deps: [dep("deep")] },
        { id: "derive", deps: [dep("syn")] },
        ...["deep", "syn", "cc", "dev-only"].map((id) => ({ id, deps: [] })),
      ],
    },
  };
  const { components } = crates(meta, new Map([["linked@1.0.0", "ab"]]), ["app"]);
  const scopes = Object.fromEntries(components.map((c) => [c.name, c.scope]));
  assert.deepEqual(scopes, { app: "required", linked: "required", deep: "required", derive: "excluded", syn: "excluded", cc: "excluded" });
  const linked = components.find((c) => c.name === "linked");
  assert.deepEqual(linked.hashes, [{ alg: "SHA-256", content: "ab" }]);
  assert.equal(linked.licenses[0].expression, "MIT OR Apache-2.0");
  assert.throws(() => crates(meta, new Map(), ["gone"]), /gone/);
});

test("checksums come from the lock files", () => {
  const sums = lockSums('[[package]]\nname = "a"\nversion = "1"\nchecksum = "ff"\n\n[[package]]\nname = "local"\nversion = "2"\n');
  assert.deepEqual([...sums], [["a@1", "ff"]]);
  const [p, ...rest] = npmPackages({
    packages: {
      "": { name: "root" },
      "node_modules/a/node_modules/@s/b": { version: "2.0.0", integrity: `sha512-${Buffer.from("x").toString("base64")}`, license: "MIT" },
      "node_modules/tool": { version: "1.0.0", dev: true },
    },
  });
  assert.equal(rest.length, 0);
  assert.equal(p.purl, "pkg:npm/%40s/b@2.0.0");
  assert.deepEqual(p.hashes, [{ alg: "SHA-512", content: "78" }]);
});

test("the inventory of this repository is complete and does not change from one run to the next", () => {
  const make = () => sbom("x86_64-unknown-linux-gnu", "neo-test-x86_64-linux.tar.gz");
  const bom = make();
  assert.equal(JSON.stringify(bom), JSON.stringify(make()));
  const names = new Set(bom.components.map((c) => c.name));
  for (const n of ["neo-server", "neo-tools", "neo-cli", "rusqlite", "tokio", "react", "rtk"]) assert.ok(names.has(n), n);
  // Every reference of the graph is a component, listed once.
  const refs = bom.components.map((c) => c["bom-ref"]);
  assert.equal(new Set(refs).size, refs.length);
  const known = new Set([...refs, "neo"]);
  for (const d of bom.dependencies) for (const r of [d.ref, ...d.dependsOn]) assert.ok(known.has(r), r);
  // What comes from a registry has its checksum and its licence.
  for (const c of bom.components.filter((c) => c.purl && !c.name.startsWith("neo-"))) {
    assert.ok(c.hashes?.length, `${c.name} has no checksum`);
    assert.ok(c.licenses?.length, `${c.name} has no licence`);
  }
});

test("a licence is allowed when one of its choices is", () => {
  const ok = ["MIT", "Apache-2.0"];
  assert.deepEqual(refused("MIT", ok), []);
  assert.deepEqual(refused("(GPL-3.0 OR MIT)", ok), []);
  assert.deepEqual(refused("MIT AND GPL-3.0", ok), ["GPL-3.0"]);
});

test("an exception needs a reason, a date still to come and a use", () => {
  const p = (licence) => ({ name: "@x/y", version: "1", licenses: [{ expression: licence }] });
  const policy = (e) => ({ licenses: ["MIT"], licenseExceptions: e ? [e] : [], advisories: [] });
  const e = { package: "@x/*", license: "GPL-3.0", reason: "why", until: "2030-01-01" };
  const today = "2029-01-01";
  assert.match(problems(policy(), [p("GPL-3.0")], [], today)[0], /non permise/);
  assert.deepEqual(problems(policy(e), [p("GPL-3.0")], [], today), []);
  assert.match(problems(policy(e), [p("GPL-3.0")], [], "2030-01-02")[0], /périmée/);
  assert.match(problems(policy({ ...e, reason: "" }), [p("GPL-3.0")], [], today)[0], /reason/);
  assert.match(problems(policy(e), [p("MIT")], [], today)[0], /ne sert plus/);
  assert.match(problems(policy(), [{ name: "z", version: "1" }], [], today)[0], /aucune licence/);
});

test("only high and critical advisories count, each once", () => {
  const via = (severity, id) => ({ name: "a", severity, title: "t", url: `https://github.com/advisories/${id}` });
  const found = advisoriesOf({ vulnerabilities: { a: { via: [via("high", "GHSA-aaaa-bbbb-cccc"), via("low", "GHSA-dddd-eeee-ffff")] }, b: { via: ["a", via("high", "GHSA-aaaa-bbbb-cccc")] } } });
  assert.deepEqual(found.map((f) => f.id), ["GHSA-aaaa-bbbb-cccc"]);
  const policy = { licenses: [], licenseExceptions: [], advisories: [] };
  assert.match(problems(policy, [], found, "2029-01-01")[0], /GHSA-aaaa-bbbb-cccc/);
});
