import { tr } from "@/lib/i18n";
// Suggestions de l'écran vide, tirées de ce que l'on sait du travail en cours : la dernière conversation, une
// tâche Kanban à faire avancer, des changements git. Sans rien de tout cela, des débuts de demande génériques.
// Pures, testées dans suggestions.test.ts.

export type Suggestion =
  | { id: string; kind: "draft"; label: string; text: string }
  | { id: string; kind: "resume"; label: string; sessionId: string; title: string };

export type Context = {
  recent?: { id: string; title: string; messages: number } | null;
  task?: { title: string; status: string } | null;
  git?: { changed: number; branch?: string | null; ahead?: number } | null;
  /** Requests written for the agent of the conversation: they take the place of the generic ones. */
  examples?: string[];
};

const draft = (id: string, label: string, text = label): Suggestion => ({ id, kind: "draft", label, text });

/** Pour tout agent : écrire, chercher, résumer. */
export const GENERIC: Suggestion[] = [
  draft("g-write", tr("Rédige un message à propos de…"), tr("Rédige un message à propos de ")),
  draft("g-search", tr("Cherche des informations sur…"), tr("Cherche des informations sur ")),
  draft("g-summary", tr("Résume ce document"), tr("Résume ce document : ")),
  draft("g-plan", tr("Aide-moi à préparer…"), tr("Aide-moi à préparer ")),
];

/** Quand le dossier de la conversation est un dépôt de code. */
export const CODE: Suggestion[] = [
  draft("g-structure", tr("Explique la structure de ce projet")),
  draft("g-bug", tr("Trouve et corrige le bug dans…"), tr("Trouve et corrige le bug dans ")),
  draft("g-tests", tr("Écris des tests pour…"), tr("Écris des tests pour ")),
  draft("g-git", tr("Résume les derniers changements git")),
];

const short = (s: string, n = 40) => (s.length > n ? `${s.slice(0, n - 1).trimEnd()}…` : s);

const TASK_VERB: Record<string, string> = { blocked: tr("Débloque"), running: tr("Fais le point sur"), ready: tr("Commence"), todo: tr("Commence") };

/** Au plus quatre suggestions : le contexte d'abord, puis des génériques qui ne font pas doublon. */
export function buildSuggestions(c: Context, max = 4): Suggestion[] {
  const out: Suggestion[] = [];
  if (c.recent && c.recent.messages > 0 && c.recent.title.trim()) {
    out.push({ id: "recent", kind: "resume", label: tr("Reprendre : {0}", short(c.recent.title.trim())), sessionId: c.recent.id, title: c.recent.title });
  }
  if (c.examples?.length) {
    const own = c.examples.slice(0, max).map((e, i) => draft(`ex-${i}`, short(e, 60), e));
    // The way back to the last conversation stays, on top of the four.
    return [...out, ...own];
  }
  if (c.git && c.git.changed > 0) {
    const n = c.git.changed;
    out.push({ id: "git-changes", kind: "draft", label: n > 1 ? tr("Résume les {0} fichiers modifiés", n) : tr("Résume le fichier modifié"), text: tr("Résume les changements en cours dans git ({0} fichier{1} modifié{2}) et propose un message de commit", n, n > 1 ? "s" : "", n > 1 ? "s" : "") });
  } else if (c.git && (c.git.ahead ?? 0) > 0) {
    out.push({ id: "git-ahead", kind: "draft", label: tr("Prépare la publication ({0} commit{1} en avance)", c.git.ahead, (c.git.ahead ?? 0) > 1 ? "s" : ""), text: tr("Relis mes commits non publiés et prépare la description d'une pull request") });
  }
  const verb = c.task ? TASK_VERB[c.task.status] : undefined;
  if (c.task && verb) {
    out.push({ id: "task", kind: "draft", label: tr("{0} « {1} »", verb, short(c.task.title, 32)), text: tr("{0} la tâche « {1} »", verb, c.task.title) });
  }
  for (const g of c.git ? CODE : GENERIC) {
    if (out.length >= max) break;
    // Pas de générique sur git quand une suggestion git est déjà là.
    if (g.id === "g-git" && out.some((s) => s.id.startsWith("git"))) continue;
    out.push(g);
  }
  return out.slice(0, max);
}

/** La tâche Kanban à proposer : d'abord une bloquée, puis une en cours, puis une prête. */
export function pickTask(columns: Array<{ name: string; tasks: Array<{ title: string; status: string; mine?: boolean; owner?: string | null }> }>): { title: string; status: string } | null {
  for (const status of ["blocked", "running", "ready"]) {
    // Never a colleague's work (#174).
    const t = columns.find((c) => c.name === status)?.tasks.find((x) => !x.owner || x.mine !== false);
    if (t) return { title: t.title, status };
  }
  return null;
}
