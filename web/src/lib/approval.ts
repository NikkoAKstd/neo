import { tr } from "@/lib/i18n";
// Aides d'affichage des cartes d'approbation. Elles ne décident de rien : le serveur reste juge, ces
// indications aident seulement à lire une commande vite. Pures, testées dans approval.test.ts.

export type Risk = { level: "high" | "net" | "write" | "plain"; label: string; why?: string };

const HIGH: Array<[RegExp, string]> = [
  [/\brm\s+(-[a-z]*r[a-z]*f?|-[a-z]*f[a-z]*r)\b|\brm\s+--recursive/i, tr("supprime des fichiers récursivement")],
  [/\bsudo\b|\bsu\s+-?\s*\w*\s*$/i, tr("s'exécute avec des droits élevés")],
  [/\b(curl|wget)\b[^|;&]*\|\s*(sudo\s+)?(ba|z|da)?sh\b/i, tr("exécute un script téléchargé")],
  [/\bgit\s+push\b[^;&|]*(--force\b|-f\b)/i, tr("réécrit l'historique distant")],
  [/\bgit\s+reset\s+--hard\b|\bgit\s+clean\b[^;&|]*-[a-z]*f/i, tr("jette des changements non commités")],
  [/\bchmod\s+(-R\s+)?[0-7]*7{2,3}\b|\bchown\s+-R\b/i, tr("change des droits en masse")],
  [/\b(mkfs|dd\s+if=|fdisk|shutdown|reboot)\b/i, tr("agit sur un disque ou la machine")],
  [/>\s*\/dev\/(sd|nvme|disk)/i, tr("écrit sur un disque")],
  [/\bdrop\s+(table|database)\b/i, tr("supprime des données SQL")],
];
const NET = /\b(curl|wget|ssh|scp|rsync|nc|ncat|telnet|ftp|git\s+(clone|fetch|pull|push)|pip\s+install|npm\s+(i|install)|cargo\s+install)\b/i;
const WRITE = /(^|[^>])>{1,2}\s*[^&\s]|\btee\b|\bmv\b|\bcp\b|\bsed\s+-i\b|\bmkdir\b|\btouch\b|\bgit\s+(commit|add|checkout|merge|rebase)\b/i;

export function riskOf(command: string): Risk {
  const file = fileAction(command);
  if (file) return { level: "write", label: tr("Écrit des fichiers") };
  for (const [re, why] of HIGH) if (re.test(command)) return { level: "high", label: tr("Risque élevé"), why };
  if (NET.test(command)) return { level: "net", label: tr("Accès réseau") };
  if (WRITE.test(command)) return { level: "write", label: tr("Écrit des fichiers") };
  // Rien de reconnu n'est pas « sans risque » : la carte n'affirme rien, on lit la commande.
  return { level: "plain", label: "" };
}

/** Ce que la carte montre d'une action de fichier, lu dans le texte fixe du serveur (`write_file x (create or replace, …)`). */
export type FileAction = { kind: "write" | "edit" | "patch" | "restore"; path: string; tool: string };

export function fileAction(command: string): FileAction | null {
  if (command.includes("\n")) return null;
  let m = /^write_file (.+) \(create or replace, \d+ bytes\)$/.exec(command);
  if (m) return { kind: "write", path: m[1]!, tool: "write_file" };
  m = /^patch_file multi-file patch on \d+ file\(s\): (.+)$/.exec(command);
  if (m) return { kind: "patch", path: m[1]!, tool: "patch_file" };
  m = /^patch_file (.+) \(replace one exact match\)$/.exec(command);
  if (m) return { kind: "edit", path: m[1]!, tool: "patch_file" };
  m = /^checkpoint restore (.+) \(replaces the file with the saved version\)$/.exec(command);
  return m ? { kind: "restore", path: m[1]!, tool: "checkpoint" } : null;
}

export const fileActionLabel = (a: FileAction): string =>
  a.kind === "write" ? tr("Créer ou remplacer un fichier") : a.kind === "edit" ? tr("Modifier un fichier") : a.kind === "patch" ? tr("Modifier plusieurs fichiers") : tr("Remettre une ancienne version d'un fichier");

export type Line = { sign: "+" | "-" | " "; text: string };
const lines = (sign: Line["sign"], text: string): Line[] => text.replace(/\n$/, "").split("\n").map((t) => ({ sign, text: t }));

/**
 * Ce qui sera écrit, d'après l'appel d'outil en cours que la carte concerne : le contenu d'un fichier, ou les lignes
 * retirées et ajoutées. `null` si l'appel ne se retrouve pas avec certitude (la carte garde alors l'extrait du serveur).
 */
export function fileChange(a: FileAction, running: Array<{ name: string; args?: unknown }>): Line[] | null {
  const norm = (p: unknown) => String(p ?? "").trim().replace(/^\.\//, "");
  const calls = running.filter((t) => {
    const g = (t.args ?? {}) as Record<string, unknown>;
    return t.name === a.tool && (a.kind === "patch" ? typeof g.patch === "string" : norm(g.path) === norm(a.path));
  });
  if (calls.length !== 1) return null;
  const g = calls[0]!.args as Record<string, unknown>;
  if (a.kind === "write" && typeof g.content === "string") return lines("+", g.content);
  if (a.kind === "edit" && typeof g.old_string === "string" && typeof g.new_string === "string") return [...lines("-", g.old_string), ...(g.new_string === "" ? [] : lines("+", g.new_string))];
  if (a.kind === "patch")
    return String(g.patch)
      .replace(/\n$/, "")
      .split("\n")
      .map((t) => (t.startsWith("+") && !t.startsWith("+++") ? { sign: "+", text: t.slice(1) } : t.startsWith("-") && !t.startsWith("---") ? { sign: "-", text: t.slice(1) } : { sign: " ", text: t }));
  return null;
}

/** La description du serveur (anglais, texte fixe) en clair ; ce qui n'est pas reconnu en entier reste tel quel. */
export function describeApproval(description: string): string {
  const d = description.trim();
  // L'avertissement reste en tête : une longue description ne doit pas le repousser hors de vue.
  const tainted = /^\[untrusted content in context \((.+?)\)\] ([\s\S]+)$/.exec(d);
  if (tainted) return `${tr("Attention : l'agent a déjà lu du contenu extérieur dans cette conversation ({0}).", tainted[1]!.replace(/\+(\d+) more$/, "+$1"))}\n${describeApproval(tainted[2]!)}`;
  if (d === "Run this shell command in the session workspace") return tr("Lancer cette commande dans l'espace de la conversation.");
  if (d === "Start this shell command in the BACKGROUND (it keeps running after this call, until the session ends) in the session workspace")
    return tr("Lancer cette commande en arrière-plan : elle continue après cet appel, jusqu'à la fin de la session.");
  if (d === "use the isolated desktop: a screen of its own, with the files of the workspace and none of your accounts")
    return tr("Se servir du bureau isolé : un écran à part, avec les fichiers de l'espace de travail et aucun de vos comptes");
  if (d === "see the screen of your own computer: every window on it, except the ones neo hides")
    return tr("Voir l'écran de votre ordinateur : toutes ses fenêtres, sauf celles que neo masque");
  const own = /^use (.+) on your own computer \((.+)\), with your accounts$/.exec(d);
  if (own) return tr("Se servir de {0} sur votre ordinateur ({1}), avec vos comptes", own[1]!, own[2]!);
  const host = /^Run this shell command in the host folder `([^`]+)`$/.exec(d);
  if (host) return tr("Lancer cette commande dans le dossier {0} du serveur.", host[1]!);
  // L'extrait du contenu arrive sur une ligne : on lui rend ses retours à la ligne.
  const starts = /^Create or replace a file in the session workspace\. Content starts with: ([\s\S]*)$/.exec(d);
  if (starts) return tr("Début du contenu : {0}", starts[1]!.replace(/\\n/g, "\n").trim());
  return d;
}

/** Où vaut une règle « ne plus demander » : rien à dire pour l'espace de la conversation, le cas courant. */
export function rulePlace(place: string): string {
  const folder = /host folder `([^`]+)`/.exec(place)?.[1];
  const background = place.includes("BACKGROUND") ? tr("en arrière-plan") : "";
  return [folder ? tr("dossier {0}", folder) : "", background].filter(Boolean).join(", ");
}

/** Délai lisible : « 4 min 58 s », « 45 s ». */
export const waitLabel = (s: number): string => (s >= 60 ? tr("{0} min {1} s", Math.floor(s / 60), s % 60) : tr("{0} s", s));

/**
 * Une carte vient d'apparaître : pendant ce court instant, un clic ou une touche visait encore la précédente (elles
 * s'affichent au même endroit) et ne doit pas approuver celle-ci.
 */
export const SETTLE_MS = 600;

/** Touche → choix, parmi ceux que la carte offre : o (une fois), s (session), a (toujours), n (refuser). */
export function keyChoice(key: string, choices: string[]): string | null {
  const map: Record<string, string> = { o: "once", s: "session", a: "always", n: "deny" };
  const c = map[key.toLowerCase()];
  if (!c) return null;
  return c === "deny" || choices.includes(c) ? c : null;
}

/** Secondes restantes avant refus automatique, jamais sous zéro ; null sans délai. */
export function remaining(timeoutS: number | undefined, elapsedMs: number): number | null {
  if (!timeoutS) return null;
  return Math.max(0, Math.ceil(timeoutS - elapsedMs / 1000));
}
