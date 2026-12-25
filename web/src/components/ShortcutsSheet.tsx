"use client";

import { tr } from "@/lib/i18n";
import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { isMac, shortcutGroups } from "@/lib/shortcuts";
import { Icon } from "./Icon";

export const SHORTCUTS_EVENT = "neo:shortcuts";

/** Feuille d'aide : tous les raccourcis. `?` l'ouvre (hors champ de saisie), Échap la ferme. */
export function ShortcutsSheet() {
  const [open, setOpen] = useState(false);
  const [mac, setMac] = useState(false);
  const box = useRef<HTMLDivElement>(null);
  const back = useRef<HTMLElement | null>(null);

  useEffect(() => {
    setMac(isMac());
    const show = () => {
      back.current = document.activeElement as HTMLElement | null;
      setOpen(true);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "?" || e.ctrlKey || e.metaKey || e.altKey) return;
      const t = e.target as HTMLElement | null;
      if (t && (t.tagName === "INPUT" || t.tagName === "TEXTAREA" || t.tagName === "SELECT" || t.isContentEditable)) return;
      if (document.querySelector("[aria-modal='true']")) return;
      e.preventDefault();
      show();
    };
    window.addEventListener("keydown", onKey);
    window.addEventListener(SHORTCUTS_EVENT, show);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener(SHORTCUTS_EVENT, show);
    };
  }, []);
  useEffect(() => {
    if (open) box.current?.focus();
  }, [open]);

  if (!open) return null;
  const close = () => {
    setOpen(false);
    back.current?.focus?.();
  };
  return createPortal(
    <div className="pal-back" onPointerDown={(e) => e.target === e.currentTarget && close()}>
      <div
        ref={box}
        className="keys"
        role="dialog"
        aria-modal="true"
        aria-label={tr("Raccourcis clavier")}
        tabIndex={-1}
        onKeyDown={(e) => {
          if (e.key === "Escape") {
            e.preventDefault();
            close();
          } else if (e.key === "Tab") e.preventDefault();
        }}
      >
        <div className="keys-head">
          <h2>{tr("Raccourcis clavier")}</h2>
          <button type="button" className="icon-btn" aria-label={tr("Fermer")} onClick={close}>
            <Icon name="close" size={16} />
          </button>
        </div>
        <div className="keys-grid">
          {shortcutGroups(mac).map((g) => (
            <section key={g.title}>
              <h3>{g.title}</h3>
              <dl>
                {g.items.map((s) => (
                  <div key={s.label}>
                    <dt>
                      {s.keys.map((alt, i) => (
                        <span key={i} className="keys-alt">
                          {i > 0 && <span className="muted">{" "}{tr("ou")}{" "}</span>}
                          {alt.map((k) => (
                            <kbd key={k}>{k}</kbd>
                          ))}
                        </span>
                      ))}
                    </dt>
                    <dd>{s.label}</dd>
                  </div>
                ))}
              </dl>
            </section>
          ))}
        </div>
      </div>
    </div>,
    document.body,
  );
}
