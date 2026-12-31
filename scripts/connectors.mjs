#!/usr/bin/env node
// neo avec Slack, Teams et les programmes qui appellent son API : lance les tests et en fait un tableau par fournisseur, où
// l'on voit ce qui est simulé, vérifié contre une doublure stricte (contrat) ou contre le vrai service (réel).
// Mode d'emploi et comptes à préparer : docs/contributing/connector-tests.md.
//
// Usage : node scripts/connectors.mjs [slack] [teams] [programs] [--mocked] [--contract] [--live]    sans option : mocked et contract
//         node scripts/connectors.mjs --table DOSSIER...                                             le tableau seul, sans rien lancer
//
// Les résultats vont dans $NEO_CONNECTORS_REPORT (target/connectors par défaut), une ligne JSON par scénario.
import { spawn } from "node:child_process";
import { appendFileSync, existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = join(fileURLToPath(import.meta.url), "../..");

/** Les tests simulés de chaque fournisseur, et ce que le vrai service demande (les mêmes noms que dans connectors/*.rs). */
export const PROVIDERS = {
  slack: {
    title: "Slack",
    mocked: ["--test", "chat", "--", "--skip", "microsoft", "--skip", "teams"],
    needs: ["NEO_LIVE_SLACK_TEAM", "NEO_LIVE_SLACK_PERSON", "NEO_LIVE_SLACK_CHANNEL", "NEO_LIVE_SLACK_APP_TOKEN", "NEO_LIVE_SLACK_BOT_TOKEN"],
  },
  teams: {
    title: "Microsoft Teams",
    mocked: ["--test", "chat", "--", "microsoft", "teams"],
    needs: ["NEO_LIVE_TEAMS_APP_ID", "NEO_LIVE_TEAMS_TENANT", "NEO_LIVE_TEAMS_SECRET", "NEO_LIVE_TEAMS_TEAM", "NEO_LIVE_TEAMS_CHANNEL", "NEO_LIVE_TEAMS_PERSON"],
  },
  programs: {
    title: "Programs calling the API",
    mocked: ["--test", "openai_api", "--"],
    needs: ["NEO_LIVE_MODEL_URL", "NEO_LIVE_MODEL_NAME", "NEO_LIVE_MODEL_KEY"],
  },
};
const COVERAGES = ["mocked", "contract", "live"];

/** Remplace chaque secret par le nom de sa variable, et dit lesquels ont été vus. */
export function mask(text, env) {
  const seen = [];
  for (const [name, value] of Object.entries(env)) {
    if (!/^NEO_LIVE_.*(TOKEN|SECRET|KEY)$/.test(name) || (value ?? "").trim().length < 6) continue;
    if (!text.includes(value.trim())) continue;
    seen.push(name);
    text = text.replaceAll(value.trim(), `[${name}]`);
  }
  return { text, seen };
}

/** Les tests d'une sortie de `cargo test`, en lignes de résultat. */
export function rowsOf(output, provider) {
  return [...output.matchAll(/^test (\S+)(?: - should panic)? \.\.\. (?:.*\n)*?.*?\b(ok|FAILED|ignored)\b/gm)].map(([, scenario, r]) => ({
    provider, coverage: "mocked", scenario, simulated: [], calls: [], why: "", result: { ok: "passed", FAILED: "failed", ignored: "skipped" }[r],
  }));
}

const NOT_ASKED = { scenario: "all", result: "skipped", why: "not asked for", simulated: [], calls: [], ms: 0 };
const cell = (s = "") => String(s).replace(/[<>|`\n]/g, (c) => `&#${c.charCodeAt(0)};`);

/** Le tableau : une ligne par fournisseur, une colonne par sorte de couverture ; puis chaque échec et ce qui n'a pas tourné. */
export function table(rows, providers = Object.keys(PROVIDERS)) {
  const state = (p, c) => {
    const mine = rows.filter((r) => r.provider === p && r.coverage === c);
    const n = (k) => mine.filter((r) => r.result === k).length;
    if (!mine.length) return "⚠️ no result";
    const not = n("skipped") ? `, ${n("skipped")} not run` : "";
    if (n("failed")) return `❌ ${n("failed")} failed, ${n("passed")} passed${not}`;
    return n("passed") ? `✅ ${n("passed")} passed${not}` : "⚪ not run";
  };
  const title = (p) => PROVIDERS[p]?.title ?? p;
  const lines = [
    "| Provider | Mocked | Contract (strict stand-in) | Live (real service) |",
    "|---|---|---|---|",
    ...providers.map((p) => `| ${title(p)} | ${COVERAGES.map((c) => state(p, c)).join(" | ")} |`),
  ];
  const failed = rows.filter((r) => r.result === "failed");
  if (failed.length) {
    lines.push("", "| Failed | Scenario | Step | Calls (method, status, error, id) |", "|---|---|---|---|");
    for (const r of failed) {
      const calls = r.calls.slice(-6).map((c) => [c.method, c.status, c.error, c.id && `id ${c.id}`, c.provoked && "provoked"].filter(Boolean).join(" "));
      lines.push(`| ${title(r.provider)}, ${r.coverage} | ${cell(r.scenario)} | ${cell(r.why)} | ${calls.map(cell).join("<br>")} |`);
    }
  }
  const skipped = rows.filter((r) => r.result === "skipped" && r.coverage !== "mocked");
  if (skipped.length) lines.push("", ...skipped.map((r) => `- ${title(r.provider)}, ${r.coverage}, not run: ${cell(r.scenario)} (${cell(r.why)})`));
  const acted = rows.filter((r) => r.coverage === "live" && r.result === "passed" && r.simulated.length);
  if (acted.length) lines.push("", `- Live, with the message or the press of the person simulated: ${acted.map((r) => cell(`${title(r.provider)} ${r.scenario}`)).join(", ")}`);
  return lines.join("\n");
}

export function read(dirs) {
  return dirs.flatMap((d) => {
    let files = [];
    try {
      files = readdirSync(d, { recursive: true }).filter((f) => f.endsWith(".jsonl")).sort();
    } catch {}
    return files.flatMap((f) => readFileSync(join(d, f), "utf8").split("\n").filter(Boolean).map((l) => JSON.parse(l)));
  });
}

/** Lance `cargo test`, sans jamais laisser passer un secret à l'écran. */
function cargo(args, env) {
  return new Promise((done) => {
    // `--workspace` : avec `-p`, les options des dépendances changent, et neo-server se recompile.
    const p = spawn("cargo", ["test", "--workspace", ...args], { cwd: ROOT, env, stdio: ["inherit", "pipe", "pipe"] });
    let all = "";
    const leaked = new Set();
    for (const s of [p.stdout, p.stderr]) {
      let rest = "";
      const show = (text) => {
        const m = mask(text, env);
        m.seen.forEach((n) => leaked.add(n));
        all += m.text;
        process.stderr.write(m.text);
      };
      s.setEncoding("utf8").on("data", (d) => {
        // Par lignes entières : un secret coupé en deux morceaux ne serait pas reconnu.
        rest += d;
        const at = rest.lastIndexOf("\n") + 1;
        show(rest.slice(0, at));
        rest = rest.slice(at);
      });
      s.on("end", () => show(rest));
    }
    p.on("error", () => done({ ok: false, all: "", leaked: [] }));
    p.on("close", (code) => done({ ok: code === 0, all, leaked: [...leaked] }));
  });
}

async function run(providers, coverages) {
  const dir = resolve(process.env.NEO_CONNECTORS_REPORT || join(ROOT, "target/connectors"));
  mkdirSync(dir, { recursive: true });
  const problems = [];
  for (const p of providers) {
    for (const c of coverages) {
      const file = join(dir, `${p}-${c}.jsonl`);
      rmSync(file, { force: true });
      const one = (result, why, write = writeFileSync) => write(file, `${JSON.stringify({ provider: p, coverage: c, scenario: "all", result, why, simulated: [], calls: [], ms: 0 })}\n`);
      const env = { ...process.env, NEO_CONNECTORS_REPORT: dir };
      if (c === "live") {
        // Dit avant de compiler quoi que ce soit.
        const missing = PROVIDERS[p].needs.filter((n) => !process.env[n]?.trim());
        if (missing.length) {
          one("skipped", `not set: ${missing.join(", ")}`);
          continue;
        }
        env.NEO_LIVE = "1";
      } else {
        // Les tests simulés n'ont pas à connaître les comptes d'essai.
        for (const n of Object.keys(env)) if (n.startsWith("NEO_LIVE")) delete env[n];
      }
      const named = [...(c === "contract" && p === "slack" ? ["contract::slack_by_hand"] : []), `${c}::${p}`];
      const args = c === "mocked" ? PROVIDERS[p].mocked : ["--test", "connectors", "--", "--include-ignored", "--exact", "--nocapture", ...named];
      const got = await cargo(args, env);
      if (c === "mocked") writeFileSync(file, rowsOf(got.all, p).map((r) => `${JSON.stringify(r)}\n`).join(""));
      if (!got.ok && !read([dir]).some((r) => r.provider === p && r.coverage === c && r.result === "failed")) one("failed", "the tests did not run to their end", appendFileSync);
      if (!got.ok) problems.push(`${p} ${c}`);
      if (got.leaked.length) problems.push(`${p} ${c}: the output held ${got.leaked.join(", ")}`);
    }
  }
  // Ce qui n'a pas été demandé n'est pas « sans résultat ».
  for (const p of providers) {
    for (const c of COVERAGES) {
      const file = join(dir, `${p}-${c}.jsonl`);
      if (!existsSync(file)) writeFileSync(file, `${JSON.stringify({ ...NOT_ASKED, provider: p, coverage: c })}\n`);
    }
  }
  return { dir, problems };
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const args = process.argv.slice(2);
  if (args[0] === "--table") {
    console.log(table(read(args.slice(1))));
  } else {
    const coverages = COVERAGES.filter((c) => args.includes(`--${c}`));
    const providers = args.filter((a) => !a.startsWith("--"));
    const bad = args.filter((a) => (a.startsWith("--") ? !COVERAGES.includes(a.slice(2)) : !Object.hasOwn(PROVIDERS, a)));
    if (bad.length) {
      console.error(`connectors: ${bad.join(" ")} ?`);
      process.exit(2);
    }
    const chosen = providers.length ? providers : Object.keys(PROVIDERS);
    const kinds = coverages.length ? coverages : ["mocked", "contract"];
    const { dir, problems } = await run(chosen, kinds);
    const rows = read([dir]).filter((r) => chosen.includes(r.provider) && kinds.includes(r.coverage));
    for (const provider of chosen) {
      for (const coverage of COVERAGES.filter((c) => !kinds.includes(c))) rows.push({ ...NOT_ASKED, provider, coverage });
    }
    console.log(`\n${table(rows, chosen)}`);
    for (const p of problems) console.error(`connectors: ${p}`);
    process.exitCode = problems.length ? 1 : 0;
  }
}
