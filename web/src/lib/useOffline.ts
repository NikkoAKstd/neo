"use client";

import { useEffect, useRef, useState } from "react";
import { OFFLINE_EVENT, offlineSince, offlineSupported, syncOffline } from "./offline";

/** L'heure de la dernière copie (ms), `null` si cet appareil ne garde rien ; suit les changements. */
export function useOfflineSince(): number | null {
  const [since, setSince] = useState<number | null>(null);
  useEffect(() => {
    const read = () => setSince(offlineSupported() ? offlineSince() : null);
    read();
    window.addEventListener(OFFLINE_EVENT, read);
    return () => window.removeEventListener(OFFLINE_EVENT, read);
  }, []);
  return since;
}

/** Pas plus d'une mise à jour par minute, et jamais dans les premières secondes d'une page. */
const EVERY = 60_000;
const FIRST = 4_000;

/** Tient les copies à jour : à la connexion, puis après chaque tour terminé. */
export function useOfflineSync(online: boolean, running: boolean): void {
  const on = useOfflineSince() !== null;
  const last = useRef(0);
  useEffect(() => {
    if (!on || !online || running) return;
    const t = setTimeout(() => {
      last.current = Date.now();
      // Le réseau a pu tomber : la prochaine connexion recommence.
      void syncOffline().catch(() => undefined);
    }, Math.max(FIRST, last.current + EVERY - Date.now()));
    return () => clearTimeout(t);
  }, [on, online, running]);
}
