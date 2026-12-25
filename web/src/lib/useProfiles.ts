"use client";

import { useEffect, useState } from "react";
import { profiles, type Profile } from "./settings";

let cache: Profile[] | null = null;

/** Les profils du serveur, lus une fois par onglet quand la connexion est ouverte (silencieux en cas d'échec). */
export function useProfiles(connected: boolean): Profile[] {
  const [list, setList] = useState<Profile[]>(cache ?? []);
  useEffect(() => {
    if (!connected || cache) return;
    let live = true;
    profiles()
      .then((p) => {
        cache = p;
        if (live) setList(p);
      })
      .catch(() => undefined);
    return () => {
      live = false;
    };
  }, [connected]);
  return list;
}
