"use client";

import { useEffect } from "react";
import { askConfirm } from "@/components/Dialogs";
import { tr } from "./i18n";
import { holdUnsaved, mayLeaveWith } from "./unsaved";

const ASK = () => askConfirm({ title: tr("Abandonner vos modifications ?"), help: tr("Ce document a des changements non enregistrés."), ok: tr("Abandonner"), danger: true });

/** À demander avant de fermer un écran autrement que par un lien : oui s'il n'y a rien à perdre, sinon la personne choisit. */
export const mayLeave = (): Promise<boolean> => mayLeaveWith(ASK);

/**
 * Tant qu'il reste des changements non enregistrés, partir se demande : par l'application pour un lien du menu, par le
 * navigateur (son propre texte) pour fermer ou recharger l'onglet.
 */
export function useUnsaved(dirty: boolean): void {
  useEffect(() => {
    if (!dirty) return;
    const release = holdUnsaved();
    let leaving = false;
    const onUnload = (e: BeforeUnloadEvent) => e.preventDefault();
    const onClick = (e: MouseEvent) => {
      const a = (e.target as Element | null)?.closest?.<HTMLAnchorElement>("a[href]");
      // Un nouvel onglet, un téléchargement ou une ancre ne quitte pas la page.
      if (leaving || !a || a.target === "_blank" || a.hasAttribute("download") || e.ctrlKey || e.metaKey || e.shiftKey || e.button !== 0) return;
      const to = new URL(a.href, window.location.href);
      if (to.origin !== window.location.origin || to.pathname === window.location.pathname) return;
      e.preventDefault();
      e.stopPropagation();
      void ASK().then((ok) => {
        if (!ok) return;
        leaving = true;
        a.click();
      });
    };
    window.addEventListener("beforeunload", onUnload);
    window.addEventListener("click", onClick, true);
    return () => {
      release();
      window.removeEventListener("beforeunload", onUnload);
      window.removeEventListener("click", onClick, true);
    };
  }, [dirty]);
}
