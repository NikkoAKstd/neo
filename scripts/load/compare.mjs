#!/usr/bin/env node
// Compares the results of the load test with the stored baseline: `node scripts/load/compare.mjs results.jsonl`.
// Exits with 1 when something got clearly worse. `--save` writes the baseline instead.
// The tolerances are wide on purpose: the machines of GitHub are not all alike, and most of the time measured is that
// of the simulated model.
import { readFileSync, writeFileSync } from "node:fs";

const BASELINE = new URL("./baseline.json", import.meta.url);
const HIGHER = [
  // [measure, factor, margin]: worse beyond `baseline * factor + margin`.
  ["queued_ms.p95", 1.5, 300],
  ["provider_ms.p95", 1.5, 300],
  ["tools_ms.p95", 1.5, 300],
  ["total_ms.p95", 1.5, 500],
  ["cancel_ms.p95", 2, 300],
  ["memory_mib", 1.2, 20],
];

const at = (r, path) => path.split(".").reduce((v, k) => v?.[k], r);
const key = (r) => `${r.scenario}, ${r.users} people, ${r.slots} slots`;
export const parse = (text) => text.split("\n").filter((l) => l.trim()).map((l) => JSON.parse(l));

/** What got worse, in sentences. */
export function regressions(results, baseline) {
  const now = new Map(results.map((r) => [key(r), r]));
  const bad = [];
  for (const was of baseline) {
    const r = now.get(key(was));
    if (!r) {
      bad.push(`${key(was)}: not measured`);
      continue;
    }
    for (const [path, factor, margin] of HIGHER) {
      const [before, after] = [at(was, path), at(r, path)];
      if (before === undefined) continue;
      const limit = Math.round(before * factor + margin);
      if (!(after <= limit)) bad.push(`${key(was)}: ${path} ${after}, baseline ${before}, limit ${limit}`);
    }
    // These two fail on purpose, by an amount that varies.
    const onPurpose = ["postgres_cuts", "overload"].includes(r.scenario);
    if (!onPurpose && r.failed > was.failed) bad.push(`${key(was)}: ${r.failed} turns failed`);
  }
  return bad;
}

export function table(results) {
  const cols = [
    ["scenario", "scenario"], ["people", "users"], ["slots", "slots"], ["failed", "failed"],
    ["queue p50/p95/p99", "queued_ms"], ["model", "provider_ms"], ["tools", "tools_ms"],
    ["total", "total_ms"], ["stop", "cancel_ms"], ["CPU % of a core", "cpu_percent"], ["memory MiB", "memory_mib"],
  ];
  const cell = (v) => (v === undefined ? "" : typeof v === "object" ? `${v.p50} / ${v.p95} / ${v.p99}` : v);
  const line = (cells) => `| ${cells.join(" | ")} |`;
  return [line(cols.map((c) => c[0])), line(cols.map(() => "---")),
    ...results.map((r) => line(cols.map((c) => cell(r[c[1]]))))].join("\n");
}

if (process.argv[1]?.endsWith("compare.mjs")) {
  const args = process.argv.slice(2);
  const file = args.find((a) => !a.startsWith("--"));
  if (!file) {
    console.error("usage: compare.mjs results.jsonl [--save]");
    process.exit(2);
  }
  const results = parse(readFileSync(file, "utf8"));
  console.log(`${results[0]?.machine ?? "unknown machine"}\n\n${table(results)}`);
  if (args.includes("--save")) {
    writeFileSync(BASELINE, `[\n${results.map((r) => `  ${JSON.stringify(r)}`).join(",\n")}\n]\n`);
  } else {
    const bad = regressions(results, JSON.parse(readFileSync(BASELINE, "utf8")));
    console.log(bad.length ? `\nWorse than the baseline:\n${bad.map((b) => `- ${b}`).join("\n")}` : "\nNo regression.");
    if (bad.length) process.exit(1);
  }
}
