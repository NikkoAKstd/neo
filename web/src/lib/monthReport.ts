// Le bilan d'un mois (`GET /api/analytics/month`) : pures, testées dans monthReport.test.ts.
import { apiJson } from "./api";
import { intlLocale, tr } from "./i18n";

export type MonthNamed = { id: string; title: string; model: string; usd: number };
export type MonthSaving = { from: string; to: string; conversations: number; usd: number; would_usd: number; examples: MonthNamed[] };
export type MonthReport = {
  month: string;
  partial: boolean;
  total_usd: number;
  previous_usd: number;
  by_model: Array<{ model: string; usd: number }>;
  /** Administrators of a company only. */
  by_person?: Array<{ name: string; usd: number }>;
  by_group?: Array<{ name: string; usd: number }>;
  unpriced: string[];
  conversations: MonthNamed[];
  savings: MonthSaving[];
};
export const monthReport = (month: string) => apiJson<MonthReport>(`/api/analytics/month?month=${month}`);

/** Le mois d'aujourd'hui, comme le compte le serveur (UTC). */
export const thisMonth = (now = new Date()): string => now.toISOString().slice(0, 7);

/** Le mois `by` mois plus loin. */
export function shift(month: string, by: number): string {
  const [y = 0, m = 1] = month.split("-").map(Number);
  return new Date(Date.UTC(y, m - 1 + by, 1)).toISOString().slice(0, 7);
}

export function monthName(month: string): string {
  return new Intl.DateTimeFormat(intlLocale(), { month: "long", year: "numeric", timeZone: "UTC" }).format(new Date(`${month}-01T00:00:00Z`));
}

/** « +12 % par rapport au mois d'avant » ; vide quand il n'y a rien à comparer. */
export function versus(r: Pick<MonthReport, "partial" | "total_usd" | "previous_usd">): string {
  if (r.previous_usd < 0.01) return "";
  const pct = Math.round((r.total_usd / r.previous_usd - 1) * 100);
  const sign = pct > 0 ? `+${pct}` : `${pct}`.replace("-", "−");
  return r.partial ? tr("{0} % par rapport aux mêmes jours du mois d'avant", sign) : tr("{0} % par rapport au mois d'avant", sign);
}
