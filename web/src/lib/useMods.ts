"use client";

import { useEffect, useState } from "react";
import { apiJson } from "./api";
import { PREVIEW_MS, safeMode, withPreview, type ModView } from "./mods";
import { useConvState } from "./useConversation";

/** Émis quand l'activation d'un plugin change : les mods se relisent. */
export const MODS_EVENT = "neo:mods";

export const PREVIEW_EVENT = "neo:mod-preview";
let preview: { view: ModView; until: number } | null = null;

/** Applique le mod d'un plugin INSTALLÉ pendant 30 s, sans l'activer. */
export function startPreview(view: ModView, ms = PREVIEW_MS): void {
  preview = { view, until: Date.now() + ms };
  window.dispatchEvent(new Event(PREVIEW_EVENT));
}

export function stopPreview(): void {
  preview = null;
  window.dispatchEvent(new Event(PREVIEW_EVENT));
}

/** L'aperçu en cours et les secondes restantes ; il s'arrête seul. */
export function usePreview(): { name: string; left: number } | null {
  const [, tick] = useState(0);
  useEffect(() => {
    const on = () => tick((t) => t + 1);
    window.addEventListener(PREVIEW_EVENT, on);
    const t = setInterval(() => {
      if (preview && Date.now() >= preview.until) stopPreview();
      else if (preview) on();
    }, 500);
    return () => {
      window.removeEventListener(PREVIEW_EVENT, on);
      clearInterval(t);
    };
  }, []);
  return preview ? { name: preview.view.name, left: Math.max(0, Math.ceil((preview.until - Date.now()) / 1000)) } : null;
}

/** Mods d'interface actifs (déjà validés par le serveur). Vide en mode sûr (`?safe=1`). */
export function useMods(): ModView[] {
  const conn = useConvState().conn;
  const [mods, setMods] = useState<ModView[]>([]);
  const [tick, setTick] = useState(0);
  const [, rerender] = useState(0);
  useEffect(() => {
    const on = () => rerender((t) => t + 1);
    window.addEventListener(PREVIEW_EVENT, on);
    return () => window.removeEventListener(PREVIEW_EVENT, on);
  }, []);
  useEffect(() => {
    const on = () => setTick((t) => t + 1);
    window.addEventListener(MODS_EVENT, on);
    return () => window.removeEventListener(MODS_EVENT, on);
  }, []);
  useEffect(() => {
    if (conn !== "open") return;
    if (safeMode(window.location.search, window.sessionStorage)) {
      setMods([]);
      return;
    }
    let live = true;
    apiJson<{ mods: ModView[] }>("/api/dashboard/mods")
      .then((r) => live && setMods(r.mods))
      .catch(() => live && setMods([]));
    return () => {
      live = false;
    };
  }, [conn, tick]);
  const safe = typeof window !== "undefined" && safeMode(window.location.search, window.sessionStorage);
  return safe ? [] : withPreview(mods, preview?.view ?? null);
}
