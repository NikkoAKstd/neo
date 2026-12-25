import { tr } from "@/lib/i18n";
// Le mode CLI : les commandes de la CLI `neo` (docs/cli.md), jouées sur le même protocole que la
// WebApp. Les commandes inconnues partent comme message (c'est ainsi que `/nom-de-skill …` marche :
// le serveur développe les commandes de skills).

import type { ApprovalCard, ClarifyCard, ConvState } from "./conversation";

export type Parsed =
  | { kind: "empty" }
  | { kind: "message"; text: string }
  | { kind: "command"; name: string; args: string };

const ALIASES: Record<string, string> = { exit: "quit", q: "quit", cls: "clear", h: "help", "?": "help" };

export const COMMANDS: Array<[string, string]> = [
  ["/help", tr("cette aide")],
  ["/new [profil]", tr("nouvelle session (profil optionnel)")],
  ["/sessions [n]", tr("sessions récentes (n = 20 par défaut)")],
  ["/resume <id|début>", tr("reprend une session")],
  ["/history [n]", tr("derniers messages de la session (10 par défaut)")],
  ["/title <texte>", tr("renomme la session")],
  ["/model [nom]", tr("affiche ou change le modèle de la session")],
  ["/yolo", tr("bascule : pas de carte d'approbation pour les commandes")],
  ["/usage", tr("contexte utilisé")],
  ["/skills", tr("skills activés (/nom-du-skill [instruction])")],
  ["/clear", tr("efface l'écran (Ctrl-L)")],
  ["/quit", tr("retour au chat")],
];

export function parseInput(line: string): Parsed {
  const text = line.trim();
  if (!text) return { kind: "empty" };
  // Un chemin (« /etc/hosts ») ou du texte multi-ligne est un message, pas une commande.
  const m = /^\/([A-Za-z0-9_?-]+)(?:\s+([\s\S]*))?$/.exec(text);
  if (!m || !m[1]) return { kind: "message", text };
  const raw = m[1].toLowerCase();
  const name = ALIASES[raw] ?? raw;
  return { kind: "command", name, args: (m[2] ?? "").trim() };
}

/** Noms de commandes natives (le reste d'un `/xxx` est un skill, envoyé tel quel). */
export const NATIVE = new Set(["help", "new", "sessions", "resume", "history", "title", "model", "yolo", "usage", "skills", "clear", "quit"]);

/** Réponse à une carte d'approbation tapée au clavier : seul ce que la carte offre est accepté. */
export function approvalChoice(card: ApprovalCard, answer: string): string {
  const a = answer.trim().toLowerCase();
  const map: Record<string, string> = { o: "once", once: "once", y: "once", yes: "once", oui: "once", s: "session", session: "session", a: "always", always: "always" };
  const choice = map[a];
  return choice && card.choices.includes(choice) ? choice : "deny";
}

/** Le texte d'une carte d'approbation, comme dans le terminal. */
export function approvalPrompt(card: ApprovalCard): string[] {
  const offered = [
    card.choices.includes("once") && "[o]nce",
    card.choices.includes("session") && "[s]ession",
    card.choices.includes("always") && "[a]lways",
    tr("[d]eny (par défaut)"),
  ].filter(Boolean);
  return [
    tr("⚠  Approbation requise{0}", card.description ? ` : ${card.description}` : ""),
    `   $ ${card.command}`,
    `   ${offered.join(" / ")} >`,
  ];
}

export function clarifyPrompt(card: ClarifyCard, index: number): string[] {
  const q = card.questions[index];
  if (!q) return [];
  const lines = [`?  ${q.question}`];
  q.choices.forEach((c, i) => lines.push(`   ${i + 1}) ${c}`));
  lines.push(q.choices.length ? tr("   numéro du choix ou texte libre >") : tr("   réponse >"));
  return lines;
}

/** Un numéro de choix devient le choix ; tout autre texte est la réponse libre. */
export function clarifyAnswer(card: ClarifyCard, index: number, input: string): string {
  const q = card.questions[index];
  const t = input.trim();
  const n = Number(t);
  if (q && Number.isInteger(n) && n >= 1 && n <= q.choices.length) return q.choices[n - 1] ?? t;
  return t;
}

export function usageLines(s: ConvState): string[] {
  const u = s.usage;
  if (!u.contextMax) return [tr("Pas encore de mesure de contexte (elle arrive après le premier tour).")];
  const pct = u.contextPercent ?? Math.round(((u.contextUsed ?? 0) / u.contextMax) * 100);
  return [tr("Contexte : {0} / {1} jetons ({2} %)", u.contextUsed ?? "?", u.contextMax, pct)];
}

/** Début d'identifiant : unique parmi les sessions listées, sinon `null` (ambigu ou inconnu). */
export function matchSessionId(ids: string[], prefix: string): string | null {
  const p = prefix.trim();
  if (!p) return null;
  if (ids.includes(p)) return p;
  const hits = ids.filter((id) => id.startsWith(p));
  return hits.length === 1 ? (hits[0] ?? null) : null;
}
