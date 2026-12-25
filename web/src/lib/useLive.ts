"use client";

import { useEffect, useSyncExternalStore } from "react";
import { gateway } from "./gateway";
import { liveFromRows, sameLive, type LiveSession } from "./live";

/** Assez court pour qu'une demande se voie vite ; une page cachée relit moins souvent (elle ne sert qu'aux notifications). */
const EVERY_MS = 4_000;
const HIDDEN_MS = 15_000;

const NONE: LiveSession[] = [];
let current = NONE;
const listeners = new Set<() => void>();
let timer: ReturnType<typeof setTimeout> | null = null;
let offs: Array<() => void> = [];
let asked = 0;

function publish(next: LiveSession[]): void {
  if (sameLive(current, next)) return;
  current = next;
  for (const cb of listeners) cb();
}

async function read(): Promise<void> {
  if (timer) clearTimeout(timer);
  timer = null;
  const n = ++asked;
  const gw = gateway();
  if (gw.connection === "open") {
    try {
      const r = await gw.call<{ sessions?: unknown }>("session.active_list", {});
      if (n === asked) publish(liveFromRows(r.sessions));
    } catch {
      /* relu au prochain passage */
    }
  } else publish(NONE);
  if (n !== asked || listeners.size === 0) return;
  timer = setTimeout(() => void read(), document.hidden ? HIDDEN_MS : EVERY_MS);
}

/** Relit tout de suite : après une réponse donnée, ou un tour qui commence ou finit ici. */
export const refreshLive = (): void => {
  if (listeners.size > 0) void read();
};

function subscribe(cb: () => void): () => void {
  listeners.add(cb);
  if (listeners.size === 1) {
    const shown = () => !document.hidden && refreshLive();
    document.addEventListener("visibilitychange", shown);
    offs = [gateway().onState((s) => s === "open" && refreshLive()), () => document.removeEventListener("visibilitychange", shown)];
    void read();
  }
  return () => {
    listeners.delete(cb);
    if (listeners.size > 0) return;
    if (timer) clearTimeout(timer);
    timer = null;
    asked++;
    for (const off of offs) off();
    offs = [];
  };
}

/** L'état de toutes les conversations dont un tour tourne ; une seule lecture partagée par tous les composants. */
export const useLive = (): LiveSession[] => useSyncExternalStore(subscribe, () => current, () => NONE);

/** Les conversations montrées par une page autre que le chat (Oracle) : leurs demandes sont déjà sous les yeux. */
let watched: readonly string[] = [];
const watchers = new Set<() => void>();
const setWatched = (next: string[]) => {
  watched = next;
  for (const cb of watchers) cb();
};
export function useWatching(id: string | null): void {
  useEffect(() => {
    if (!id) return;
    setWatched([...watched, id]);
    return () => setWatched(watched.filter((x) => x !== id));
  }, [id]);
}
const NOBODY: readonly string[] = [];
const onWatched = (cb: () => void) => {
  watchers.add(cb);
  return () => void watchers.delete(cb);
};
export const useWatched = (): readonly string[] => useSyncExternalStore(onWatched, () => watched, () => NOBODY);
