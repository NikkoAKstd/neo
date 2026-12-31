// Met en tableau les lignes écrites par les essais (RÉSULTAT<tab>OÙ<tab>ÉTAPE<tab>DÉTAIL).
//
// Usage : node report.mjs TAG DOSSIER ATTENDU...    ATTENDU : un nom d'essai ; sans aucune ligne, il est dit « not run »
//         node report.mjs --notes FICHIER PARTIE < tableau.md    remplace la partie d'un texte de release, ou l'ajoute
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";

const MARK = { ok: "✅ passed", failed: "❌ failed", skipped: "⚪ not checked" };

export function table(tag, text, expected = []) {
  const rows = text.split("\n").filter(Boolean).map((l) => l.split("\t"));
  const names = [...new Set([...expected, ...rows.map((r) => r[1])])];
  const cell = (s = "") => s.replace(/\x1b\[[0-9;]*m/g, "").replace(/[<>|`]/g, (c) => `&#${c.charCodeAt(0)};`);
  const lines = names.map((n) => {
    const mine = rows.filter((r) => r[1] === n);
    const bad = mine.filter((r) => r[0] === "failed");
    const skipped = mine.filter((r) => r[0] === "skipped");
    const state = !mine.length ? "⚠️ not run" : bad.length ? MARK.failed : skipped.length === mine.length ? MARK.skipped : MARK.ok;
    const note = [...bad.map((r) => `${r[2]}: ${r[3]}`), ...skipped.map((r) => `not checked: ${r[2]} (${r[3]})`)].map(cell).join("<br>");
    return `| ${n} | ${state} | ${mine.filter((r) => r[0] === "ok").length} | ${note} |`;
  });
  const steps = rows.map((r) => `| ${r[1]} | ${cell(r[2])} | ${MARK[r[0]] ?? r[0]} | ${cell(r[3])} |`);
  return {
    summary: [`| ${tag} on | Result | Steps passed | To know |`, "|---|---|---|---|", ...lines].join("\n"),
    details: ["| Where | Step | Result | Detail |", "|---|---|---|---|", ...steps].join("\n"),
  };
}

/** Le texte de la release avec la partie `name` à jour, le reste intact. */
export function withPart(notes, name, body) {
  const [open, close] = [`<!-- trials:${name} -->`, `<!-- /trials:${name} -->`];
  const block = `${open}\n${body.trim()}\n${close}`;
  const at = notes.indexOf(open);
  const end = notes.indexOf(close);
  if (at >= 0 && end > at) return notes.slice(0, at) + block + notes.slice(end + close.length);
  const title = "## Tried in real conditions";
  return `${notes.trimEnd()}\n\n${notes.includes(title) ? "" : `${title}\n\n`}${block}\n`;
}

if (process.argv[1]?.endsWith("report.mjs")) {
  const args = process.argv.slice(2);
  if (args[0] === "--notes") {
    process.stdout.write(withPart(readFileSync(args[1], "utf8"), args[2], readFileSync(0, "utf8")));
  } else {
    const [tag, dir, ...expected] = args;
    let files = [];
    try {
      files = readdirSync(dir, { recursive: true }).filter((f) => f.endsWith(".tsv")).sort();
    } catch {}
    const t = table(tag, files.map((f) => readFileSync(join(dir, f), "utf8")).join("\n"), expected);
    console.log(process.env.TRIAL_DETAILS ? `${t.summary}\n\n${t.details}` : t.summary);
  }
}
