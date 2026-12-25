import { decimal } from "./numbers";
import { intlLocale, tr } from "@/lib/i18n";
// Aide au choix d'un modèle : coûts, fenêtre de contexte, niveaux d'effort, filtres du catalogue.
// Fonctions pures (testées dans models.test.ts) : l'affichage vit dans les composants.

import type { CatalogModel, CatalogUsage } from "./settings";

/** Les niveaux d'effort que le serveur sait envoyer, du plus léger au plus fort. « none » : sans raisonnement. */
export const EFFORT_STEPS = ["minimal", "low", "medium", "high", "xhigh", "max"] as const;
export type EffortStep = (typeof EFFORT_STEPS)[number];
export const EFFORT_LABELS: Record<string, string> = {
  none: tr("Aucun"),
  minimal: tr("Minimal"),
  low: tr("Faible"),
  medium: tr("Moyen"),
  high: tr("Élevé"),
  xhigh: tr("Très élevé"),
  max: tr("Maximal"),
};
/** Rang d'un niveau : 0 = aucun, 1..6 = minimal..max. « ultra », d'anciennes versions, vaut « max ». */
export function effortRank(v: string | undefined | null): number {
  return EFFORT_STEPS.indexOf((v === "ultra" ? "max" : v) as EffortStep) + 1;
}
export const effortLabel = (level: string): string => EFFORT_LABELS[level] ?? level;

/** Ce que change chaque niveau, dit à la personne. */
export const EFFORT_HINTS: Record<string, string> = {
  none: tr("Répond directement, sans réfléchir. Le plus rapide."),
  minimal: tr("À peine un temps de réflexion, pour les demandes simples."),
  low: tr("Réflexion courte : rapide et économique."),
  medium: tr("L'équilibre entre rapidité et profondeur."),
  high: tr("Réfléchit longuement : code, analyses, plans."),
  xhigh: tr("Réflexion approfondie, nettement plus lente et plus coûteuse."),
  max: tr("Toute la réflexion possible : le plus lent et le plus coûteux."),
};

/** Les crans à proposer, du plus bas au plus haut. Niveaux inconnus : ceux que tout fournisseur comprend. */
export function effortSteps(levels: string[] | null | undefined): string[] {
  if (!levels) return ["low", "medium", "high"];
  return [...new Set(levels)].filter((l) => l === "none" || effortRank(l) > 0).sort((a, b) => effortRank(a) - effortRank(b));
}

/** Le cran le plus proche de `level`, le plus bas à égalité (la règle du serveur) ; `null` si le niveau est inconnu. */
export function nearestEffort(level: string, steps: string[]): string | null {
  const want = effortRank(level);
  if ((want === 0 && level !== "none") || steps.length === 0) return null;
  return steps.reduce((best, s) => (Math.abs(effortRank(s) - want) < Math.abs(effortRank(best) - want) ? s : best));
}

export function formatTokens(n: number | null | undefined): string {
  if (!n) return "—";
  if (n >= 1_000_000) return `${decimal(n / 1_000_000, n % 1_000_000 ? 1 : 0)} M`;
  if (n >= 1000) return `${Math.round(n / 1000)} k`;
  return String(n);
}

/** Prix en dollars par million de tokens (« 0,15 $ »). Gratuit : « gratuit ». Inconnu : « — ». */
export function formatPrice(p: number | null | undefined): string {
  if (p == null) return "—";
  if (p === 0) return tr("gratuit");
  const digits = p < 1 ? 3 : 2;
  return `${new Intl.NumberFormat(intlLocale(), { maximumFractionDigits: digits, minimumFractionDigits: p < 10 ? 2 : 0 }).format(p)} $`;
}

/** Un tour de travail typique d'un agent : beaucoup de contexte relu, peu de sortie. */
export const TYPICAL_TURN = { input: 20_000, output: 2_000 } as const;
export function turnCost(priceIn: number | null | undefined, priceOut: number | null | undefined, t = TYPICAL_TURN): number | null {
  if (priceIn == null || priceOut == null) return null;
  return (priceIn * t.input + priceOut * t.output) / 1_000_000;
}
export function formatCost(c: number | null): string {
  if (c == null) return "—";
  if (c === 0) return "0 $";
  if (c < 0.001) return `< ${decimal(0.001, 3)} $`;
  return `${new Intl.NumberFormat(intlLocale(), { maximumFractionDigits: c < 0.1 ? 3 : 2 }).format(c)} $`;
}

/** Position d'une fenêtre sur une échelle logarithmique de 4 k à 2 M (0..1), pour la jauge de contexte. */
export function contextShare(n: number | null | undefined): number {
  if (!n || n <= 0) return 0;
  const lo = Math.log(4_000);
  const hi = Math.log(2_000_000);
  return Math.min(1, Math.max(0.04, (Math.log(n) - lo) / (hi - lo)));
}

/**
 * Le nom d'un modèle déclaré à l'écran : le nom choisi, sinon l'alias ; le modèle principal tiré de `llm:` s'appelle
 * `default` dans la configuration, ce qui ne dit rien : on montre son identifiant.
 */
export const modelName = (m: { alias: string; label?: string | null; id: string }): string => m.label?.trim() || (m.alias === "default" ? m.id : m.alias);

export const USAGE_LABELS: Record<CatalogUsage, string> = {
  chat: "Chat",
  multimodal: "Multimodal",
  embedding: "Embeddings",
  image: "Images",
  audio: "Audio",
  decisions: tr("Décisions"),
  video: tr("Vidéo"),
  rerank: "Rerank",
  other: tr("Autre"),
};

/**
 * Un modèle déclaré convient-il à un usage ? `chat` : un modèle de texte ; `vision` : un modèle de texte qui lit les
 * images ; sinon la sortie attendue (`image`, `transcription`, `speech`). La sortie vient du nom du modèle : une
 * indication pour trier une liste, jamais une interdiction.
 */
export function suits(m: { output?: string; supports_vision?: boolean }, expect: "chat" | "vision" | "image" | "transcription" | "speech" | "video"): boolean {
  const out = m.output ?? "chat";
  if (expect === "chat") return out === "chat";
  if (expect === "vision") return out === "chat" && !!m.supports_vision;
  return out === expect;
}

export type CatalogFilter = {
  q: string;
  usage: CatalogUsage | "all";
  vision: boolean;
  tools: boolean;
  reasoning: boolean;
  hideDeclared: boolean;
  sort: "name" | "price" | "context";
};
export const NO_FILTER: CatalogFilter = { q: "", usage: "all", vision: false, tools: false, reasoning: false, hideDeclared: false, sort: "name" };

/** Prix moyen pondéré d'un tour typique, pour trier ; inconnu en dernier. */
function sortCost(m: CatalogModel): number {
  return turnCost(m.price_input, m.price_output) ?? Number.POSITIVE_INFINITY;
}

export function filterCatalog(models: CatalogModel[], f: CatalogFilter): CatalogModel[] {
  const terms = f.q.toLowerCase().split(/\s+/).filter(Boolean);
  const out = models.filter((m) => {
    if (f.usage !== "all" && m.usage !== f.usage) return false;
    if (f.vision && !m.supports_vision) return false;
    if (f.tools && !m.supports_tools) return false;
    if (f.reasoning && !m.supports_reasoning) return false;
    if (f.hideDeclared && m.declared) return false;
    if (!terms.length) return true;
    const hay = `${m.id} ${m.name ?? ""}`.toLowerCase();
    return terms.every((t) => hay.includes(t));
  });
  if (f.sort === "price") out.sort((a, b) => sortCost(a) - sortCost(b) || a.id.localeCompare(b.id));
  else if (f.sort === "context") out.sort((a, b) => (b.context_window ?? 0) - (a.context_window ?? 0) || a.id.localeCompare(b.id));
  return out;
}

/** Combien de lignes de chaque usage, pour les pastilles du filtre. */
export function usageCounts(models: CatalogModel[]): Array<[CatalogUsage, number]> {
  const n = new Map<CatalogUsage, number>();
  for (const m of models) n.set(m.usage, (n.get(m.usage) ?? 0) + 1);
  return (Object.keys(USAGE_LABELS) as CatalogUsage[]).filter((u) => n.has(u)).map((u) => [u, n.get(u) ?? 0]);
}

type Priced = { price_input?: number | null; price_output?: number | null; price_cache_read?: number | null };

/** Coût estimé d'une session au prix du modèle donné ; null si un prix manque. Les jetons relus du cache comptent à leur prix, au plein tarif s'il est inconnu. */
export function sessionCost(input: number | undefined, output: number | undefined, cached: number | undefined, price: Priced | null | undefined): number | null {
  if (input == null || output == null || price?.price_input == null || price.price_output == null) return null;
  const reread = Math.min(cached ?? 0, input);
  return ((input - reread) * price.price_input + reread * (price.price_cache_read ?? price.price_input) + output * price.price_output) / 1_000_000;
}

/** Le nom d'un provider dans une liste. Le provider implicite (`llm:`) peut porter le même nom qu'un
 *  provider déclaré (deux « openrouter ») : il est alors marqué « par défaut ». */
export const providerName = (p: { slug: string; name: string; is_default?: boolean }, all: { slug: string; name: string }[]): string =>
  p.is_default && all.some((o) => o.slug !== p.slug && o.name === p.name) ? `${p.name} · ${tr("par défaut")}` : p.name;
