"use client";

import { useCallback, useEffect, useRef, useState } from "react";
import { usePathname, useRouter } from "next/navigation";
import { tr } from "./i18n";
import { isNavigation, wantedFrom, withConversation } from "./convUrl";
import { CHAT_PATH as CHAT, surfaceOf } from "./surface";
import { useConv, useConvState } from "./useConversation";

/**
 * Relie la conversation ouverte à l'adresse du chat : un rechargement la rouvre, « précédent » revient à la précédente, et
 * une notification touchée ouvre la sienne (page fermée : `/?resume=…` ; page ouverte : message du service worker). Une
 * conversation demandée avant que le socket soit ouvert attend qu'il le soit.
 */
export function useConversationUrl(): void {
  const conv = useConv();
  const st = useConvState();
  const router = useRouter();
  const path = usePathname() ?? CHAT;
  const wanted = useRef<string | null>(null);
  // La conversation que l'adresse montre déjà : dit si un changement est une navigation.
  const shown = useRef<string | null>(null);
  const [asked, setAsked] = useState(0);

  const want = useCallback(
    (id: string) => {
      wanted.current = id;
      conv.expect(id);
      setAsked((n) => n + 1);
    },
    [conv],
  );

  useEffect(() => {
    if (surfaceOf(window.location.pathname)) {
      const id = wantedFrom(window.location.search);
      if (id) {
        shown.current = id;
        want(id);
      }
    }
    const onPop = () => {
      if (!surfaceOf(window.location.pathname)) return;
      const id = wantedFrom(window.location.search);
      shown.current = id;
      if (id === conv.getState().storedId) return;
      if (id) want(id);
      else conv.startDraft();
    };
    const onMessage = (e: MessageEvent) => {
      const d = e.data as { type?: string; session?: string } | null;
      if (d?.type !== "neo:open" || !d.session) return;
      want(d.session);
      router.push(CHAT);
    };
    window.addEventListener("popstate", onPop);
    const sw = "serviceWorker" in navigator ? navigator.serviceWorker : null;
    sw?.addEventListener("message", onMessage);
    return () => {
      window.removeEventListener("popstate", onPop);
      sw?.removeEventListener("message", onMessage);
    };
  }, [conv, router, want]);

  // La conversation demandée s'ouvre dès que le serveur répond.
  useEffect(() => {
    const id = wanted.current;
    if (!id || st.conn !== "open") return;
    wanted.current = null;
    if (id === conv.getState().storedId) return;
    conv.resume(id).catch(() => {
      conv.note(tr("Cette conversation n'existe plus, ou n'est pas accessible avec ce compte."), "error");
      setAsked((n) => n + 1);
    });
  }, [conv, st.conn, asked]);

  // L'adresse suit la conversation ouverte.
  useEffect(() => {
    const on = surfaceOf(path);
    if (!on || surfaceOf(window.location.pathname) !== on || wanted.current) return;
    // L'écran qui s'affiche a pu mettre de côté la conversation de l'autre : l'état du moment, pas celui du rendu.
    const now = conv.getState();
    if (now.opening || now.storedId !== st.storedId) return;
    const next = withConversation(window.location.href, st.storedId);
    const moved = isNavigation(shown.current, st.storedId, !!st.fromDraft);
    shown.current = st.storedId;
    if (next === window.location.href) return;
    // `null` : Next garde son propre état d'historique et n'y voit pas un changement de page.
    if (moved) window.history.pushState(null, "", next);
    else window.history.replaceState(null, "", next);
  }, [conv, path, st.storedId, st.opening, st.fromDraft, asked]);
}
