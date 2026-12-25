import { intlLocale, tr } from "@/lib/i18n";
// Le widget Métriques : à partir de l'usage du serveur, une série à afficher selon la période, la mesure, la vue
// (par jour ou par modèle) et le filtre de modèles. Pures, testées dans metrics.test.ts.

import type { Usage } from "./settings";

export type Metric = "tokens" | "cost" | "calls" | "sessions";
export type View = "days" | "models";
export type MetricsConfig = { metric: Metric; view: View; models: string[] };

export const METRIC_LABEL: Record<Metric, string> = { tokens: tr("Jetons"), cost: tr("Coût estimé"), calls: tr("Appels au modèle"), sessions: tr("Sessions") };
export const VIEW_LABEL: Record<View, string> = { days: tr("Par jour"), models: tr("Par modèle") };

/** Ce que le serveur sait détailler : le coût et les appels n'existent que par modèle (le détail journalier n'a que jetons et sessions). */
export const supportsDays = (m: Metric): boolean => m === "tokens" || m === "sessions";

export type Row = { key: string; label: string; value: number; input?: number; output?: number };
export type Series = { rows: Row[]; total: number; max: number; view: View; coerced: boolean; unit: string };

const UNIT = (): Record<Metric, string> => ({ tokens: tr("jetons"), cost: "$", calls: tr("appels"), sessions: tr("sessions") });

export function buildSeries(u: Usage, c: MetricsConfig): Series {
  // Une mesure sans détail journalier s'affiche par modèle, et on le dit.
  const view: View = c.view === "days" && !supportsDays(c.metric) ? "models" : c.view;
  const coerced = view !== c.view;
  let rows: Row[];
  if (view === "days") {
    rows = u.daily.map((d) => ({
      key: d.day,
      label: d.day.slice(5),
      value: c.metric === "sessions" ? d.sessions : d.input_tokens + d.output_tokens,
      input: d.input_tokens,
      output: d.output_tokens,
    }));
  } else {
    const keep = c.models.length > 0 ? new Set(c.models) : null;
    rows = u.by_model
      .filter((m) => !keep || keep.has(m.model))
      .map((m) => ({
        key: m.model,
        label: m.model,
        value: c.metric === "cost" ? m.estimated_cost : c.metric === "calls" ? m.api_calls : c.metric === "sessions" ? m.sessions : m.input_tokens + m.output_tokens,
        input: m.input_tokens,
        output: m.output_tokens,
      }))
      .sort((a, b) => b.value - a.value || a.label.localeCompare(b.label))
      .slice(0, 10);
  }
  const total = rows.reduce((s, r) => s + r.value, 0);
  return { rows, total, max: Math.max(1, ...rows.map((r) => r.value)), view, coerced, unit: UNIT()[c.metric] };
}

/** Les modèles que l'usage connaît, pour les pastilles du filtre. */
export const modelNames = (u: Usage): string[] => [...new Set(u.by_model.map((m) => m.model))].sort();

export function formatValue(metric: Metric, v: number): string {
  if (metric === "cost") return v > 0 && v < 0.01 ? "< 0,01 $" : `${new Intl.NumberFormat(intlLocale(), { minimumFractionDigits: 2, maximumFractionDigits: 2 }).format(v)} $`;
  return new Intl.NumberFormat(intlLocale(), { notation: v >= 10_000 ? "compact" : "standard", maximumFractionDigits: 1 }).format(v);
}
