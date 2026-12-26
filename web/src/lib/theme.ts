/** Thème de l'interface : sombre, clair, ou celui du système. Mémorisé dans le navigateur (sans lui, valable pour l'onglet). */
export type Theme = "dark" | "light" | "auto";
export const THEME_KEY = "neo.theme";
export const THEME_EVENT = "neo:theme";
export function applyTheme(t: Theme): void {
  document.documentElement.dataset.theme = t;
  try {
    localStorage.setItem(THEME_KEY, t);
  } catch {
    /* stockage indisponible : le choix vaut pour cet onglet */
  }
  window.dispatchEvent(new CustomEvent(THEME_EVENT, { detail: t }));
}
export function currentTheme(): Theme {
  if (typeof document === "undefined") return "dark";
  const t = document.documentElement.dataset.theme;
  return t === "light" || t === "auto" ? t : "dark";
}
