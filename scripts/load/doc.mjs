#!/usr/bin/env node
// Writes the tables of docs/capacity.md and docs/fr/capacity.md from the baseline: `node scripts/load/doc.mjs`.
// `--check` only says whether they match it.
import { readFileSync, writeFileSync } from "node:fs";

const root = new URL("../../", import.meta.url);
const read = (p) => readFileSync(new URL(p, root), "utf8");
const runs = JSON.parse(read("scripts/load/baseline.json"));
const of = (scenario) => runs.filter((r) => r.scenario === scenario);
const s = (ms) => (ms / 1000).toFixed(1);

const TEXT = {
  en: {
    n: (v) => v,
    chat: ["People writing at once", "Slots", "Wait: median / 95 % / 99 % (s)", "Turns per second", "Processor (% of a core)", "Memory (MiB)"],
    chatTitle: (m) => `Machine: ${m} (a GitHub runner), which also runs the simulated model and PostgreSQL 16.\n\nConversations, on SQLite:`,
    otherTitle: "The other scenarios. The time of a turn is split between the wait, the model, the tools and the person who approves (0.1 s here):",
    other: ["Scenario", "People", "Slots", "Wait, 95 % (s)", "Model, 95 % (s)", "Tools, 95 % (s)", "Sub-agents, 95 % (s)", "Total, 95 % (s)", "Failed"],
    names: {
      slow_model: "A model that takes 2 s to begin", tools: "A tool, then a command to approve",
      forgotten_cards: "10 other conversations wait for an approval",
      sub_agents: "Three sub-agents each", rooms: "A room of two agents each", jobs: "15 scheduled jobs at the same time",
      postgres: "PostgreSQL", postgres_cuts: "PostgreSQL that cuts the connections every 0.5 s",
      overload: "Room for 12 messages only",
    },
    rest: (c, o, j) => `- **Stopping**: ${c.users} people who press Stop at once are all answered in less than ${c.cancel_ms.p99 < 100 ? "0.1" : s(c.cancel_ms.p99)} s.
- **Too many messages**: with room for 12 messages, ${o.failed} of ${o.turns} are refused, all with the explanation; the others are answered.
- **Scheduled jobs**: started just before ${j.users} people write, ${j.jobs - j.jobs_started_before_the_last_person} of ${j.jobs} wait until everyone is answered; none is lost.
- **Cut connections**: neo opens them again. Only the turns that were using the database at that moment fail.`,
  },
  fr: {
    n: (v) => String(v).replace(".", ","),
    chat: ["Personnes qui écrivent à la fois", "Places", "Attente : médiane / 95 % / 99 % (s)", "Tours par seconde", "Processeur (% d'un cœur)", "Mémoire (Mio)"],
    chatTitle: (m) => `Machine : ${m.replace("GiB", "Gio")} (un runner GitHub), qui fait aussi tourner le modèle simulé et PostgreSQL 16.\n\nConversations, avec SQLite :`,
    otherTitle: "Les autres scénarios. La durée d'un tour se partage entre l'attente, le modèle, les outils et la personne qui donne son accord (0,1 s ici) :",
    other: ["Scénario", "Personnes", "Places", "Attente, 95 % (s)", "Modèle, 95 % (s)", "Outils, 95 % (s)", "Sous-agents, 95 % (s)", "Total, 95 % (s)", "Échecs"],
    names: {
      slow_model: "Un modèle qui met 2 s à commencer", tools: "Un outil, puis une commande à accepter",
      forgotten_cards: "10 autres conversations attendent un accord",
      sub_agents: "Trois sous-agents chacun", rooms: "Un salon de deux agents chacun", jobs: "15 tâches planifiées en même temps",
      postgres: "PostgreSQL", postgres_cuts: "PostgreSQL qui coupe les connexions toutes les 0,5 s",
      overload: "De la place pour 12 messages seulement",
    },
    rest: (c, o, j) => `- **Arrêter** : ${c.users} personnes qui appuient sur Stop en même temps ont toutes leur réponse en moins de ${c.cancel_ms.p99 < 100 ? "0,1" : s(c.cancel_ms.p99).replace(".", ",")} s.
- **Trop de messages** : avec de la place pour 12 messages, ${o.failed} sur ${o.turns} sont refusés, tous avec l'explication ; les autres ont leur réponse.
- **Tâches planifiées** : lancées juste avant que ${j.users} personnes écrivent, ${j.jobs - j.jobs_started_before_the_last_person} sur ${j.jobs} attendent que tout le monde ait sa réponse ; aucune n'est perdue.
- **Connexions coupées** : neo les rouvre. Seuls échouent les tours qui utilisaient la base à cet instant.`,
  },
};

function tables(lang) {
  const t = TEXT[lang];
  const row = (cells) => `| ${cells.join(" | ")} |`;
  const table = (head, rows) => [row(head), row(head.map(() => "---")), ...rows.map(row)].join("\n");
  const sec = (v) => (v ? t.n(s(v)) : "");
  const chat = of("chat").map((r) => [r.users, r.slots,
    ["p50", "p95", "p99"].map((p) => t.n(s(r.queued_ms[p]))).join(" / "), t.n(r.turns_per_s), r.cpu_percent, r.memory_mib]);
  const other = Object.keys(t.names).flatMap(of).map((r) => [t.names[r.scenario], r.users, r.slots,
    ...["queued_ms", "provider_ms", "tools_ms", "sub_agents_ms", "total_ms"].map((k) => sec(r[k]?.p95)), r.failed]);
  const last = (name) => of(name).at(-1);
  return `${t.chatTitle(runs[0].machine)}\n\n${table(t.chat, chat)}\n\n${t.otherTitle}\n\n${table(t.other, other)}\n\n${t.rest(last("cancel"), last("overload"), last("jobs"))}`;
}

const [arg] = process.argv.slice(2);
let stale = false;
for (const [lang, file] of [["en", "docs/capacity.md"], ["fr", "docs/fr/capacity.md"]]) {
  const page = read(file);
  const next = page.replace(/<!-- measures -->[\s\S]*<!-- \/measures -->/, () => `<!-- measures -->\n${tables(lang)}\n<!-- /measures -->`);
  if (next === page) continue;
  stale = true;
  if (arg !== "--check") writeFileSync(new URL(file, root), next);
}
if (arg === "--check" && stale) {
  console.error("docs/capacity.md does not match scripts/load/baseline.json: node scripts/load/doc.mjs");
  process.exit(1);
}
