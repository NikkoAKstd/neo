"use client";

import { useCallback, useEffect, useRef, useState } from "react";
import { DRAFT_EVENT, draftKey, draftKeys, getDraft, setDraft as saveDraft } from "./drafts";

const NEW = draftKey(null);

/**
 * Le texte du composer d'une conversation : relu au changement de conversation, enregistré 300 ms après la frappe.
 * `fromDraft` : la session vient de s'ouvrir depuis l'écran vide (premier envoi, fichier joint) ; ce qui y était déjà
 * tapé la suit au lieu de rester sous « new ». `fresh` : la clé d'avant l'ouverture, si l'écran a la sienne.
 */
export function useDraft(storedId: string | null, fromDraft = false, fresh = NEW): [string, (t: string) => void] {
  const key = storedId || fresh;
  const [text, setText] = useState("");
  const latest = useRef({ key, text: "" });
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);

  const flush = useCallback(() => {
    if (timer.current) clearTimeout(timer.current);
    timer.current = null;
    try {
      saveDraft(localStorage, latest.current.key, latest.current.text);
      window.dispatchEvent(new Event(DRAFT_EVENT));
    } catch {
      /* sans stockage, pas de brouillon conservé */
    }
  }, []);

  // Changement de conversation : on enregistre l'ancien texte sous l'ancienne clé, puis on relit le nouveau.
  useEffect(() => {
    let loaded = "";
    try {
      const typed = latest.current.text;
      if (fromDraft && key !== fresh && latest.current.key === fresh && typed) {
        saveDraft(localStorage, fresh, "");
        saveDraft(localStorage, key, typed);
      }
      loaded = getDraft(localStorage, key);
    } catch {
      /* idem */
    }
    latest.current = { key, text: loaded };
    setText(loaded);
    // Recharger ou fermer la page ne démonte rien : ce qui attend encore est enregistré avant de partir.
    window.addEventListener("pagehide", flush);
    return () => {
      window.removeEventListener("pagehide", flush);
      flush();
    };
    // `fromDraft` se lit au changement de conversation, il ne le déclenche pas.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key, flush]);

  const set = useCallback(
    (t: string) => {
      latest.current = { key: latest.current.key, text: t };
      setText(t);
      if (timer.current) clearTimeout(timer.current);
      timer.current = setTimeout(flush, t === "" ? 0 : 300);
    },
    [flush],
  );
  return [text, set];
}

/** Les conversations qui ont un brouillon, tenues à jour quand un brouillon change (dans cet onglet ou un autre). */
export function useDraftKeys(): Set<string> {
  const [keys, setKeys] = useState<Set<string>>(new Set());
  useEffect(() => {
    const read = () => {
      try {
        setKeys(draftKeys(localStorage));
      } catch {
        setKeys(new Set());
      }
    };
    read();
    window.addEventListener(DRAFT_EVENT, read);
    window.addEventListener("storage", read);
    return () => {
      window.removeEventListener(DRAFT_EVENT, read);
      window.removeEventListener("storage", read);
    };
  }, []);
  return keys;
}
