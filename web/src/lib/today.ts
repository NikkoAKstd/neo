import { intlLocale, tr } from "@/lib/i18n";
// Aides de la vue « Aujourd'hui » : dates relatives et jour courant. Pures, testées dans today.test.ts.

const DAYS = () => [tr("dim."), tr("lun."), tr("mar."), tr("mer."), tr("jeu."), tr("ven."), tr("sam.")];
const pad = (n: number) => String(n).padStart(2, "0");
const hhmm = (d: Date) => `${pad(d.getHours())}:${pad(d.getMinutes())}`;
const startOfDay = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();

/** « dans 12 min », « dans 3 h », « demain 08:30 », « lun. 08:30 », « en retard » ; null si la date est illisible. */
export function whenLabel(iso: string | null | undefined, now: Date): string | null {
  if (!iso) return null;
  const t = new Date(iso);
  if (Number.isNaN(t.getTime())) return null;
  const diff = t.getTime() - now.getTime();
  if (diff < -60_000) return tr("en retard");
  if (diff < 60_000) return tr("maintenant");
  if (diff < 3_600_000) return tr("dans {0} min", Math.round(diff / 60_000));
  const days = Math.round((startOfDay(t) - startOfDay(now)) / 86_400_000);
  if (days === 0) return diff < 6 * 3_600_000 ? tr("dans {0} h", Math.round(diff / 3_600_000)) : tr("aujourd'hui {0}", hhmm(t));
  if (days === 1) return tr("demain {0}", hhmm(t));
  if (days < 7) return `${DAYS()[t.getDay()]} ${hhmm(t)}`;
  return `${pad(t.getDate())}/${pad(t.getMonth() + 1)} ${hhmm(t)}`;
}

/** Le jour local au format `AAAA-MM-JJ`, comme les jours de l'API d'usage. */
export function localDay(now: Date): string {
  return `${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())}`;
}

export function longDate(now: Date): string {
  return now.toLocaleDateString(intlLocale(), { weekday: "long", day: "numeric", month: "long" });
}

/** Les jetons du jour parmi `daily` (jour absent : zéro). */
export function tokensOn(daily: Array<{ day: string; input_tokens: number; output_tokens: number }>, day: string): { input: number; output: number } {
  const d = daily.find((x) => x.day === day);
  return { input: d?.input_tokens ?? 0, output: d?.output_tokens ?? 0 };
}
