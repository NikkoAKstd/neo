"use client";

import { useEffect, useRef } from "react";

/** Émis quand l'application change d'adresse sans forcément changer de page (la palette, vers un autre élément de la page ouverte). */
export const NAV_EVENT = "neo:nav";

/** Annonce une navigation : une page déjà ouverte relit son adresse (elle ne se remonte pas toute seule). */
export const announceNav = (href: string): void => void window.dispatchEvent(new CustomEvent(NAV_EVENT, { detail: href }));

/** Les paramètres d'une navigation annoncée vers la page ouverte ; `null` si elle va ailleurs. */
export function navParams(href: string, here: string): URLSearchParams | null {
  const from = new URL(here);
  const to = new URL(href, from);
  const flat = (p: string) => p.replace(/\/+$/, "");
  return to.origin === from.origin && flat(to.pathname) === flat(from.pathname) ? to.searchParams : null;
}

/** Appelle `on` avec les paramètres de chaque navigation annoncée vers la page ouverte. */
export function useNavParams(on: (p: URLSearchParams) => void): void {
  const cur = useRef(on);
  cur.current = on;
  useEffect(() => {
    const h = (e: Event) => {
      const p = navParams((e as CustomEvent<string>).detail, window.location.href);
      if (p) cur.current(p);
    };
    window.addEventListener(NAV_EVENT, h);
    return () => window.removeEventListener(NAV_EVENT, h);
  }, []);
}

/**
 * Garde l'élément ouvert d'une page liste/détail dans l'adresse (`?id=…`) : le détail se met en favori, se partage et
 * survit à un rechargement. Lu une fois au chargement ; ensuite l'adresse suit la sélection (sans empiler l'historique).
 */
export function useUrlSelection(selected: string, setSelected: (id: string) => void): void {
  useEffect(() => {
    const id = new URLSearchParams(window.location.search).get("id");
    if (id) setSelected(id);
    // Lecture au montage seulement.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  useNavParams((p) => {
    const id = p.get("id");
    if (id) setSelected(id);
  });
  useEffect(() => {
    const u = new URL(window.location.href);
    if (selected) u.searchParams.set("id", selected);
    else u.searchParams.delete("id");
    if (u.href !== window.location.href) window.history.replaceState(window.history.state, "", u);
  }, [selected]);
}
