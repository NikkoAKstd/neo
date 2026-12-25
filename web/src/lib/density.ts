import { tr } from "@/lib/i18n";
// Densité de l'interface : compacte, normale, confortable. Mémorisée dans le navigateur ; posée sur <html> avant le
// premier affichage (voir layout.tsx). Pures sauf `applyDensity`.

export type Density = "compact" | "normal" | "comfort";
export const DENSITIES: Array<{ id: Density; label: string; hint: string }> = [
  { id: "compact", label: tr("Compacte"), hint: tr("Plus de texte à l'écran") },
  { id: "normal", label: tr("Normale"), hint: tr("L'équilibre par défaut") },
  { id: "comfort", label: tr("Confortable"), hint: tr("Plus d'air, texte plus grand") },
];
export const DENSITY_KEY = "neo.density";
export const DENSITY_EVENT = "neo:density";

export function normalizeDensity(v: unknown): Density {
  return v === "compact" || v === "comfort" ? v : "normal";
}

export function currentDensity(): Density {
  if (typeof document === "undefined") return "normal";
  return normalizeDensity(document.documentElement.dataset.density);
}

export function applyDensity(d: Density): void {
  if (d === "normal") delete document.documentElement.dataset.density;
  else document.documentElement.dataset.density = d;
  try {
    localStorage.setItem(DENSITY_KEY, d);
  } catch {
    /* stockage indisponible : le choix vaut pour cet onglet */
  }
  window.dispatchEvent(new CustomEvent(DENSITY_EVENT, { detail: d }));
}
