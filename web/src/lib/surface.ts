// Deux écrans montrent la conversation ouverte : le chat (`/`) et le mode Code (`/code/`), pour les sessions liées à un
// dépôt. Chacun garde la sienne : passer de l'un à l'autre ne perd rien. `surfaceMove` est pure, testée dans surface.test.ts.

import { useRouter } from "next/navigation";
import { useEffect, useRef } from "react";
import { lastChoice } from "./code";
import type { ConvState } from "./conversation";
import { useConv, useConvState } from "./useConversation";

export type Surface = "chat" | "code";

export const CHAT_PATH = "/";
export const CODE_PATH = "/code/";

/** L'écran de cette adresse, ou null si elle ne montre pas de conversation. */
export function surfaceOf(path: string): Surface | null {
  const p = path.endsWith("/") ? path : `${path}/`;
  return p === CHAT_PATH ? "chat" : p === CODE_PATH ? "code" : null;
}

export const pathOf = (s: Surface): string => (s === "code" ? CODE_PATH : CHAT_PATH);

/**
 * Que faire de la conversation ouverte sur cet écran ? `arrived` : l'écran vient de s'afficher. `opened` : elle a été
 * demandée depuis qu'on a quitté l'autre écran (et non simplement laissée ouverte là-bas).
 */
export function surfaceMove(on: Surface, st: Pick<ConvState, "storedId" | "opening" | "code">, arrived: boolean, opened: boolean): "stay" | "swap" | "go" {
  if (st.opening || !st.storedId || st.code === undefined) return "stay";
  const its: Surface = st.code ? "code" : "chat";
  if (its === on) return "stay";
  return arrived && !opened ? "swap" : "go";
}

type Kept = { id: string; title: string } | null;
/** La dernière conversation du chat, et où en était la navigation en quittant chaque écran. */
let lastChat: Kept = null;
let left = -1;

/** Garde chaque conversation sur son écran ; prépare le brouillon du mode Code avec le dernier choix. */
export function useSurface(on: Surface): void {
  const conv = useConv();
  const st = useConvState();
  const router = useRouter();
  const arrived = useRef(true);
  const now = useRef(st);
  now.current = st;

  useEffect(() => {
    const move = surfaceMove(on, st, arrived.current, conv.visits !== left);
    arrived.current = false;
    if (move === "go") router.replace(pathOf(on === "code" ? "chat" : "code"));
    else if (move === "swap" && on === "chat" && lastChat) void conv.resume(lastChat.id, lastChat.title).catch(() => conv.startDraft());
    else if (move === "swap") conv.startDraft();
  }, [conv, on, router, st]);

  useEffect(
    () => () => {
      const s = now.current;
      if (on === "chat") lastChat = s.storedId && !s.code ? { id: s.storedId, title: s.title } : null;
      left = conv.visits;
    },
    [conv, on],
  );

  // Le brouillon du chat n'a pas de dépôt ; celui du mode Code repart du dernier choix.
  const drafting = !st.liveId && !st.opening;
  const has = !!st.draft.code;
  useEffect(() => {
    if (!drafting) return;
    if (on === "code" && !has) conv.setDraft({ code: lastChoice(), project: undefined, workspace: undefined });
    if (on === "chat" && has) conv.setDraft({ code: undefined });
  }, [conv, on, drafting, has]);
}
