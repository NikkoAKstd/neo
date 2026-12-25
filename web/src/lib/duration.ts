import { tr } from "@/lib/i18n";
/** Durée lisible en français : « 45 s », « 2 min 14 s », « 1 h 05 min ». Pure, testée dans duration.test.ts. */
export function fmtDuration(totalSeconds: number): string {
  const s = Math.max(0, Math.round(totalSeconds));
  if (s < 60) return `${s} s`;
  const m = Math.floor(s / 60);
  if (m < 60) return tr("{0} min {1} s", m, String(s % 60).padStart(2, "0"));
  const h = Math.floor(m / 60);
  return tr("{0} h {1} min", h, String(m % 60).padStart(2, "0"));
}
