import { tr } from "@/lib/i18n";
import { FAN_COMMAND, FAN_NAME } from "./fanOut";
// Commandes « / » du composeur : on tape `/` en début de message, une liste propose les commandes de l'interface et les
// skills ; Entrée ou un clic choisit. Pures (testées dans slash.test.ts).

export type SlashCommand = {
  /** Sans le « / ». */
  name: string;
  /** Une phrase, dans la langue de l'interface. */
  desc: string;
  /** Argument attendu, pour l'aide (`<texte>`), ou rien. */
  arg?: string;
  kind: "native" | "custom" | "skill";
};

/** Réponse de `commands.catalog` ; `custom` : les commandes personnalisées et leurs arguments attendus. */
export type CommandCatalog = { pairs?: Array<[string, string]>; custom?: Record<string, string> };

export function catalogCommands(r: CommandCatalog): SlashCommand[] {
  return (r.pairs ?? []).map(([n, d]) => {
    const hint = r.custom?.[n];
    return { name: String(n).replace(/^\//, ""), desc: String(d ?? ""), arg: hint || undefined, kind: hint === undefined ? "skill" : "custom" };
  });
}

/** Les commandes de l'interface. L'action de chacune est dans le composeur ; ici, le catalogue. */
export function nativeCommands(): SlashCommand[] {
  const n = (name: string, desc: string, arg?: string): SlashCommand => ({ name, desc, arg, kind: "native" });
  return [
    n("compact", tr("Compresser le contexte : l'historique ancien est résumé")),
    n("new", tr("Nouvelle conversation")),
    n("title", tr("Renommer la conversation"), tr("<titre>")),
    n("model", tr("Voir ou changer le modèle de la conversation"), tr("[modèle]")),
    n("plan", tr("Mode plan : lecture seule, l'agent propose un plan"), "[on|off]"),
    n(FAN_COMMAND, tr("Mode {0} : l'agent décompose le travail entre plusieurs sous-agents", FAN_NAME), "[on|off]"),
    n("yolo", tr("Approuver automatiquement les commandes de cette conversation"), "[on|off]"),
    n("apprendre", tr("Relire la conversation : mémoire et skill")),
    n("skill", tr("Créer un skill à partir de cette conversation (et mémoriser ce qui compte)")),
    n("undo", tr("Retirer le dernier tour (message et réponse)")),
    n("help", tr("Lister les commandes")),
  ];
}

/** Ce qui empêche d'appeler une commande personnalisée `name`, ou "" (mêmes règles que le serveur, plus les commandes de cette page). */
export function commandNameError(name: string, taken: string[]): string {
  if (!/^[a-z][a-z0-9-]{0,39}$/.test(name)) return tr("De 1 à 40 lettres minuscules, chiffres et tirets, en commençant par une lettre.");
  if (nativeCommands().some((c) => c.name === name)) return tr("/{0} est déjà une commande de neo.", name);
  if (taken.includes(name)) return tr("/{0} existe déjà : ouvrez-la dans la liste.", name);
  return "";
}

const norm = (s: string) => s.normalize("NFD").replace(/[̀-ͯ]/g, "").toLowerCase();

/** Le `/mot` en cours de frappe : seulement au tout début du message et avant le premier espace. `null` ailleurs (un chemin `/etc/hosts` n'ouvre rien une fois qu'il contient un second `/`). */
export function slashAt(text: string, caret: number): { query: string } | null {
  const before = text.slice(0, caret);
  const m = /^\/([A-Za-z0-9_-]{0,40})$/.exec(before);
  return m ? { query: m[1]! } : null;
}

/** Les propositions : celles dont le nom commence par la requête d'abord, puis celles qui la contiennent ; à égalité, les commandes que la personne a écrites passent devant. Vingt-quatre au plus (la liste défile). */
export function slashCandidates(query: string, all: SlashCommand[]): SlashCommand[] {
  const q = norm(query);
  const mine = (a: SlashCommand, b: SlashCommand) => Number(b.kind === "custom") - Number(a.kind === "custom");
  const starts = all.filter((c) => norm(c.name).startsWith(q));
  const has = all.filter((c) => !norm(c.name).startsWith(q) && (norm(c.name).includes(q) || norm(c.desc).includes(q)));
  return [...starts.sort(mine), ...has.sort(mine)].slice(0, 24);
}

/** `/nom argument` -> `{ name, arg }` ; `null` si le message ne commence pas par une commande (un chemin, une phrase…). */
export function parseSlash(text: string): { name: string; arg: string } | null {
  const m = /^\/([A-Za-z][A-Za-z0-9_-]*)(?:\s+([\s\S]*))?$/.exec(text.trim());
  return m ? { name: m[1]!.toLowerCase(), arg: (m[2] ?? "").trim() } : null;
}

/** « on » / « off » (et leurs équivalents) ; `undefined` si l'argument n'en est pas un. */
export function parseSwitch(arg: string): boolean | undefined {
  const a = arg.trim().toLowerCase();
  if (["on", "oui", "1", "true"].includes(a)) return true;
  if (["off", "non", "0", "false"].includes(a)) return false;
  return undefined;
}
