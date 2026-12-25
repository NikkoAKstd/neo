import { tr } from "@/lib/i18n";
// Mise en page de lecture : le mode lecture (rail et liste de conversations masqués) et la largeur de la colonne de
// texte. Le mode lecture ne dure que pour l'onglet ; la largeur se retient. Pures sauf `apply*`, testées dans layout.test.ts.

export type Column = "narrow" | "normal" | "wide";
export const COLUMNS: Array<{ id: Column; label: string; hint: string; px: number }> = [
  { id: "narrow", label: tr("Étroite"), hint: tr("Lignes courtes, lecture posée"), px: 640 },
  { id: "normal", label: tr("Normale"), hint: tr("L'équilibre par défaut"), px: 760 },
  { id: "wide", label: tr("Large"), hint: tr("Tableaux et code plus à l'aise"), px: 960 },
];
export const COLUMN_KEY = "neo.column";
export const READING_KEY = "neo.reading";
export const LAYOUT_EVENT = "neo:layout";

export const normalizeColumn = (v: unknown): Column => (v === "narrow" || v === "wide" ? v : "normal");

export function currentColumn(): Column {
  return typeof document === "undefined" ? "normal" : normalizeColumn(document.documentElement.dataset.col);
}
export function currentReading(): boolean {
  return typeof document !== "undefined" && document.documentElement.dataset.reading === "1";
}

export function applyColumn(c: Column): void {
  if (c === "normal") delete document.documentElement.dataset.col;
  else document.documentElement.dataset.col = c;
  try {
    localStorage.setItem(COLUMN_KEY, c);
  } catch {
    /* le choix vaut pour cet onglet */
  }
  window.dispatchEvent(new Event(LAYOUT_EVENT));
}

export function applyReading(on: boolean): void {
  if (on) document.documentElement.dataset.reading = "1";
  else delete document.documentElement.dataset.reading;
  try {
    if (on) sessionStorage.setItem(READING_KEY, "1");
    else sessionStorage.removeItem(READING_KEY);
  } catch {
    /* idem */
  }
  window.dispatchEvent(new Event(LAYOUT_EVENT));
}
