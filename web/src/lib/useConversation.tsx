"use client";

import { createContext, useContext, useEffect, useMemo, useSyncExternalStore, type ReactNode } from "react";
import { Conversation, type ConvState } from "./conversation";
import { useWatching } from "./useLive";
import { gateway } from "./gateway";

const Ctx = createContext<Conversation | null>(null);

/** Une conversation et un socket pour tout l'onglet : passer de le chat au mode CLI garde la session. */
export function ConversationProvider({ children }: { children: ReactNode }) {
  const conv = useMemo(() => new Conversation(gateway()), []);
  useEffect(() => {
    conv.attach();
    return () => conv.dispose();
  }, [conv]);
  return <Ctx.Provider value={conv}>{children}</Ctx.Provider>;
}

/** Une autre conversation pour un sous-arbre (la page Oracle) : les cartes et les composants qui appellent `useConv`
 * y agissent sur elle. */
export function ConversationScope({ conv, children }: { conv: Conversation; children: ReactNode }) {
  return (
    <Ctx.Provider value={conv}>
      <Watched />
      {children}
    </Ctx.Provider>
  );
}

/** Ses demandes sont déjà sous les yeux : le bandeau « attend votre réponse » n'a pas à les répéter. */
function Watched() {
  useWatching(useConvState().storedId);
  return null;
}

/** Une conversation de plus sur le socket de l'onglet, le temps du composant. */
export function useSharedConversation(): Conversation {
  const conv = useMemo(() => new Conversation(gateway()), []);
  useEffect(() => {
    conv.attachShared();
    return () => conv.detach();
  }, [conv]);
  return conv;
}

export function useConv(): Conversation {
  const c = useContext(Ctx);
  if (!c) throw new Error("useConv hors de ConversationProvider");
  return c;
}

export function useConvState(): ConvState {
  const conv = useConv();
  return useSyncExternalStore(conv.subscribe, conv.getState, conv.getState);
}
