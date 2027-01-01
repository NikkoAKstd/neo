"use client";

import { useEffect, useState } from "react";
import { gitStatus } from "./files";
import { listBoards, loadBoard } from "./kanban";
import { listSessions, sessionLabel } from "./sessions";
import { buildSuggestions, pickTask, type Context, type Suggestion } from "./suggestions";

/**
 * Suggestions de l'écran vide. Chaque source est facultative et silencieuse en cas d'échec (pas de dépôt git,
 * pas de Kanban, pas de session) : on retombe alors sur les suggestions génériques.
 */
export function useSuggestions(enabled: boolean, connected: boolean, storedId: string | null, examples?: string[]): Suggestion[] {
  const [ctx, setCtx] = useState<Context>({});
  useEffect(() => {
    if (!enabled || !connected) return;
    let live = true;
    const merge = (p: Partial<Context>) => live && setCtx((c) => ({ ...c, ...p }));
    listSessions({ limit: 5 })
      .then((rows) => {
        const r = rows.find((x) => !x.archived && x.message_count > 0 && x.id !== storedId);
        if (r) merge({ recent: { id: r.id, title: sessionLabel(r), messages: r.message_count } });
      })
      .catch(() => undefined);
    listBoards()
      .then((b) => loadBoard(b.current))
      .then((v) => merge({ task: pickTask(v.columns) }))
      .catch(() => undefined);
    if (storedId) {
      gitStatus(`/workspace/${storedId}`)
        .then((g) => g && merge({ git: { changed: g.files.length, branch: g.branch, ahead: g.ahead } }))
        .catch(() => undefined);
    }
    return () => {
      live = false;
    };
  }, [enabled, connected, storedId]);
  return buildSuggestions({ ...ctx, examples });
}
