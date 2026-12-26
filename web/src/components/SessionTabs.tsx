"use client";

import { colon, tr } from "@/lib/i18n";
import { useCallback, useEffect, useState } from "react";
import { useConv, useConvState } from "@/lib/useConversation";
import { listSessions } from "@/lib/sessions";
import { TAB_GONE_EVENT, closeTab, loadTabs, neighbour, openTab, saveTabs, tabState, type Tab } from "@/lib/sessionTabs";
import { errorText } from "@/lib/rpc";
import { useLive } from "@/lib/useLive";
import { Icon } from "./Icon";

const LABEL = { ask: tr("attend votre réponse"), run: tr("en cours"), unread: tr("réponse non lue"), "": "" } as const;

/** Les dernières conversations ouvertes ici, en onglets : un clic pour y revenir, un point pour dire où ça en est. Invisible avec un seul onglet. */
export function SessionTabs() {
  const conv = useConv();
  const st = useConvState();
  const elsewhere = useLive();
  const [tabs, setTabs] = useState<Tab[]>([]);
  const [unread, setUnread] = useState<Set<string>>(new Set());
  useEffect(() => setTabs(loadTabs(localStorage)), []);
  useEffect(() => {
    if (!st.storedId) return;
    setTabs((t) => {
      const next = openTab(t, st.storedId!, st.title || tr("Conversation"));
      if (next !== t) saveTabs(localStorage, next);
      return next;
    });
  }, [st.storedId, st.title]);
  useEffect(() => {
    if (tabs.length < 2) return;
    let live = true;
    const load = () => {
      if (document.hidden) return;
      void listSessions({ limit: 60 }).then(
        (rows) => live && setUnread(new Set(rows.filter((r) => (r as { unread?: unknown }).unread).map((r) => r.id))),
        () => undefined,
      );
    };
    load();
    const t = setInterval(load, 20_000);
    return () => {
      live = false;
      clearInterval(t);
    };
  }, [tabs.length]);
  const drop = useCallback((id: string) => {
    setTabs((t) => {
      const next = closeTab(t, id);
      saveTabs(localStorage, next);
      return next;
    });
  }, []);
  useEffect(() => {
    const gone = (e: Event) => drop((e as CustomEvent<string>).detail);
    window.addEventListener(TAB_GONE_EVENT, gone);
    return () => window.removeEventListener(TAB_GONE_EVENT, gone);
  }, [drop]);
  if (tabs.length < 2) return null;
  const go = (t: Tab) =>
    void conv.resume(t.id, t.title).catch((e) => {
      conv.note(tr("« {0} » ne s'ouvre pas : {1}", t.title, errorText(e)), "error");
      // Conversation supprimée ailleurs : son onglet n'a plus lieu d'être.
      if (/not found/i.test(errorText(e))) drop(t.id);
    });
  const asking = st.cards.length > 0;
  // Fermer l'onglet actif passe à son voisin, comme dans un navigateur.
  const close = (id: string) => {
    const to = id === st.storedId ? neighbour(tabs, id) : null;
    drop(id);
    if (to) go(to);
  };
  return (
    <div className="stabs" role="tablist" aria-label={tr("Conversations ouvertes")}>
      {tabs.map((t) => {
        const active = t.id === st.storedId;
        const other = elsewhere.find((l) => l.id === t.id);
        const state = active ? tabState({ running: st.running, asking }, false) : tabState({ running: !!other, asking: !!other?.waiting }, unread.has(t.id));
        return (
          <span key={t.id} className={`stab${active ? " on" : ""}`}>
            <button type="button" role="tab" aria-selected={active} title={state ? `${t.title}${colon()}${LABEL[state]}` : t.title} onClick={() => !active && go(t)}>
              {state && <span className={`stab-dot ${state}`} aria-label={LABEL[state]} />}
              <span className="stab-name">{t.title}</span>
            </button>
            <button type="button" className="stab-x" aria-label={tr("Fermer l'onglet {0}", t.title)} onClick={() => close(t.id)}>
              <Icon name="close" size={12} />
            </button>
          </span>
        );
      })}
    </div>
  );
}
