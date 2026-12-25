"use client";

import { useEffect, useRef } from "react";
import { WEBPUSH_KEY } from "./webpush";
import { NOTIFY_KEY, approvalNote, doneNote, questionNote, tabTitle, type Note } from "./notify";
import type { ConvState } from "./conversation";
import { waitingElsewhere, type LiveSession } from "./live";

export function notificationsEnabled(): boolean {
  try {
    // Abonné au Web Push : le serveur notifie déjà ce téléphone, la page n'ajoute pas un doublon.
    if (localStorage.getItem(WEBPUSH_KEY) === "1") return false;
    return typeof Notification !== "undefined" && Notification.permission === "granted" && localStorage.getItem(NOTIFY_KEY) === "1";
  } catch {
    return false;
  }
}

function show(n: Note, onOpen?: () => void): void {
  try {
    const x = new Notification(n.title, { body: n.body, tag: n.tag, icon: "/icon.svg" });
    x.onclick = () => {
      window.focus();
      x.close();
      onOpen?.();
    };
  } catch {
    /* navigateur sans notifications */
  }
}

/**
 * Titre de l'onglet et notifications, pour tous les modes. Une notification ne part que si la page est cachée, que
 * la personne l'a demandée (Réglages > Apparence) et que le navigateur l'autorise.
 */
export function useAttention(st: ConvState, live: LiveSession[], open: (s: LiveSession) => void): void {
  const approval = st.cards.some((c) => c.kind === "approval");
  const question = st.cards.some((c) => c.kind !== "approval");

  // Une demande dans une conversation qu'on ne regarde pas : elle se dit dans l'onglet et, page cachée, par une notification.
  const others = waitingElsewhere(live, st.storedId);
  const other = others[0];
  useEffect(() => {
    document.title =
      !approval && !question && other
        ? tabTitle({ title: other.title, running: false, approval: !other.question, question: other.question })
        : tabTitle({ title: st.title, running: st.running, approval, question });
  }, [st.title, st.running, approval, question, other]);
  const told = useRef(new Set<string>());
  const othersKey = others.map((o) => o.id).join(" ");
  useEffect(() => {
    const now = new Set(others.map((o) => o.id));
    for (const o of others) {
      if (told.current.has(o.id) || !document.hidden || !notificationsEnabled()) continue;
      show(o.question ? questionNote(o.title) : approvalNote("", o.title), () => open(o));
    }
    told.current = now;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [othersKey]);

  const prev = useRef({ running: false, cards: 0 });
  const startedAt = useRef(0);
  const last = useRef(st);
  last.current = st;

  useEffect(() => {
    const was = prev.current;
    prev.current = { running: st.running, cards: st.cards.length };
    if (st.running && !was.running) startedAt.current = Date.now();
    if (!document.hidden || !notificationsEnabled()) return;
    if (st.cards.length > was.cards) {
      const c = st.cards[st.cards.length - 1];
      if (c?.kind === "approval") show(approvalNote(c.command, st.title));
      else if (c) show(questionNote(st.title));
      return;
    }
    if (was.running && !st.running) {
      const lastItem = st.items[st.items.length - 1];
      const failed = lastItem?.kind === "note" && lastItem.level === "error";
      const n = doneNote(st.title, (Date.now() - startedAt.current) / 1000, failed);
      if (n) show(n);
    }
  }, [st.running, st.cards, st.title, st.items]);
}
