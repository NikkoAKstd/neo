"use client";

import { useEffect, useRef, useState } from "react";
import type { ConvState } from "./conversation";
import { gitStatus } from "./files";
import { changedBy, toolPaths, type Changes, type GitLite } from "./turnchanges";

export type TurnChanges = Changes & { path: string };

const snap = async (path: string): Promise<GitLite> => {
  try {
    const g = await gitStatus(path);
    return g ? { files: g.files, added: g.added, removed: g.removed } : null;
  } catch {
    return null;
  }
};

/**
 * Ce que le dernier tour a modifié : l'état git du workspace est relevé au début et à la fin du tour, avec les
 * fichiers écrits par les outils. Effacé au tour suivant et au changement de conversation.
 */
export function useTurnChanges(st: ConvState): TurnChanges | null {
  const [changes, setChanges] = useState<TurnChanges | null>(null);
  const before = useRef<Promise<GitLite> | null>(null);
  const was = useRef(false);
  const path = st.storedId ? `/workspace/${st.storedId}` : "";

  useEffect(() => setChanges(null), [st.storedId]);

  useEffect(() => {
    if (!path) return;
    if (st.running && !was.current) {
      setChanges(null);
      before.current = snap(path);
    } else if (!st.running && was.current) {
      const start = before.current ?? Promise.resolve(null);
      // Les outils du tour : tout ce qui suit le dernier message de la personne.
      const lastUser = [...st.items].map((i) => i.kind).lastIndexOf("user");
      const tools = st.items.slice(lastUser + 1).filter((i): i is Extract<typeof i, { kind: "tool" }> => i.kind === "tool");
      const touched = toolPaths(tools);
      void Promise.all([start, snap(path)]).then(([b, a]) => {
        const c = changedBy(b, a, touched);
        setChanges(c ? { ...c, path } : null);
      });
    }
    was.current = st.running;
  }, [st.running, st.items, path]);

  return changes;
}
