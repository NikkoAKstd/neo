import { intlLocale } from "./i18n";

/** Un nombre affiché à la manière de la langue (« 4,2 » / “4.2”), sans jamais de « -0 ». */
export function decimal(n: number, digits = 1): string {
  const v = Number(n.toFixed(digits));
  return new Intl.NumberFormat(intlLocale(), { minimumFractionDigits: digits, maximumFractionDigits: digits }).format(v === 0 ? 0 : v);
}

/**
 * Un nombre tapé dans un formulaire : « 128 000 », « 128k », « 1,5 M », « 0,15 ». `null` si le champ est vide, `NaN` si
 * ce n'est pas un nombre — jamais `null` en silence, qui effacerait la valeur enregistrée.
 */
export function typedNumber(s: string): number | null {
  const t = s.replace(/[\s\u00a0\u202f_]/g, "").replace(",", ".").toLowerCase();
  if (!t) return null;
  const m = /^(\d+(?:\.\d+)?|\.\d+)([km]?)$/.exec(t);
  if (!m) return NaN;
  return Number((Number(m[1]) * (m[2] === "k" ? 1e3 : m[2] === "m" ? 1e6 : 1)).toPrecision(12));
}
