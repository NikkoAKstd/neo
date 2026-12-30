import { agentName } from "@/lib/agentName";
import { intlLocale, tr } from "@/lib/i18n";
// Le widget Dépenses : les dollars dépensés par jour, par modèle ou par profil, d'après `GET /api/analytics/cost`
// (le registre quotidien du serveur × les prix déclarés des modèles). Pures, testées dans spend.test.ts.

import { apiJson } from "./api";

export type SpendRow = { usd: number; input_tokens: number; output_tokens: number };
export type Cost = {
  period_days: number;
  total_usd: number;
  daily: Array<SpendRow & { day: string }>;
  by_model: Array<SpendRow & { model: string }>;
  by_profile: Array<SpendRow & { profile: string }>;
  /** Les modèles dont les jetons sont comptés mais pas les dollars : aucun prix déclaré. */
  unpriced: string[];
  today: { usd: number; budget_usd: number | null };
};
export const cost = (days: number) => apiJson<Cost>(`/api/analytics/cost?days=${days}`);

export type SpendView = "days" | "models" | "profiles";
export const SPEND_VIEW_LABEL: Record<SpendView, string> = { days: tr("Par jour"), models: tr("Par modèle"), profiles: tr("Par profil") };

export type SpendLine = { key: string; label: string; usd: number };

/** Les lignes à tracer : par jour dans l'ordre du temps, sinon les plus coûteuses d'abord (10 au plus). */
export function spendLines(c: Cost, view: SpendView): SpendLine[] {
  if (view === "days") return c.daily.map((d) => ({ key: d.day, label: d.day.slice(5), usd: d.usd }));
  const rows = view === "models" ? c.by_model.map((m) => ({ key: m.model, label: m.model, usd: m.usd })) : c.by_profile.map((p) => ({ key: p.profile, label: agentName(p.profile), usd: p.usd }));
  return rows.sort((a, b) => b.usd - a.usd || a.label.localeCompare(b.label)).slice(0, 10);
}

/** La part du plafond du jour déjà dépensée (0..1) ; `null` sans plafond. */
export function budgetShare(today: Cost["today"]): number | null {
  if (today.budget_usd === null || today.budget_usd <= 0) return null;
  return Math.min(1, today.usd / today.budget_usd);
}

export function formatUsd(v: number): string {
  if (v > 0 && v < 0.01) return "< 0,01 $";
  return `${new Intl.NumberFormat(intlLocale(), { minimumFractionDigits: 2, maximumFractionDigits: 2 }).format(v || 0)} $`;
}
