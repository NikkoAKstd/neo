import { tr } from "./i18n";
import type { ProviderOpt } from "./settings";

/** Du plus capable au moins capable ; un modèle sans score passe après les autres, l'ordre d'origine sinon. */
export function byScore<T>(list: T[], score: (x: T) => number | null | undefined): T[] {
  return list
    .map((x, i) => ({ x, i, s: score(x) }))
    .sort((a, b) => (b.s ?? -1) - (a.s ?? -1) || a.i - b.i)
    .map((r) => r.x);
}

/**
 * Ce que le sélecteur propose pour un provider : les modèles de TEXTE (pas les images, voix, vidéos, rerank ou décisions,
 * qui servent d'autres usages) et l'alias « Auto » du routage automatique. L'alias virtuel copie la fiche du modèle
 * qui décide : sans cette distinction il passait pour un doublon de ce modèle.
 */
export function chatChoices(p: ProviderOpt): { value: string; label: string; score?: number | null; auto?: boolean }[] {
  const out = new Map<string, { label: string; score?: number | null; auto?: boolean }>();
  if (!p.model_details?.length) {
    for (const m of p.models) out.set(m, { label: m });
    return [...out].map(([value, v]) => ({ value, ...v }));
  }
  // « Auto » d'abord : c'est le choix qui évite de penser au modèle.
  for (const d of [...p.model_details].sort((a, b) => Number(!!b.auto_router) - Number(!!a.auto_router))) {
    if (d.auto_router) {
      out.set(d.alias, { label: d.label?.trim() || tr("Auto"), auto: true });
    } else if ((d.output ?? "chat") === "chat" && !out.has(d.id)) {
      out.set(d.id, { label: d.label?.trim() || d.id, score: d.score });
    }
  }
  // « Auto » reste en tête ; les modèles suivent du plus au moins capable.
  const all = [...out].map(([value, v]) => ({ value, ...v }));
  const autos = all.filter((c) => c.auto);
  return [...autos, ...byScore(all.filter((c) => !autos.includes(c)), (c) => c.score)];
}

/**
 * Ce que le routage automatique propose : des ALIAS déclarés (`routing.auto` n'accepte qu'eux, pas l'identifiant du
 * modèle), sans l'alias virtuel « Auto ». Un palier sert une conversation : modèles de texte seulement. Le routeur,
 * lui, n'est pas filtré, sa sortie n'étant devinée que d'après son nom.
 */
export function routingChoices(providers: ProviderOpt[], role: "router" | "tier"): { value: string; label: string }[] {
  const out = new Map<string, string>();
  for (const d of providers.flatMap((p) => p.model_details ?? [])) {
    if (!d.auto_router && (role === "router" || (d.output ?? "chat") === "chat")) out.set(d.alias, d.label?.trim() || d.alias);
  }
  return [...out].map(([value, label]) => ({ value, label })).sort((a, b) => a.label.localeCompare(b.label));
}
