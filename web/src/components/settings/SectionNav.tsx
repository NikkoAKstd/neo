"use client";

import { tr } from "@/lib/i18n";
import { useEffect, useRef, useState } from "react";

type Entry = { text: string; el: HTMLElement };

/**
 * « Aller à » : les sections d'un onglet long, lues dans la page (elles arrivent au fil des chargements). Rien ne
 * s'affiche sous cinq sections : l'onglet se parcourt alors d'un coup d'œil.
 */
export function SectionNav({ children }: { children: React.ReactNode }) {
  const box = useRef<HTMLDivElement>(null);
  const [list, setList] = useState<Entry[]>([]);
  useEffect(() => {
    const root = box.current;
    if (!root) return;
    let t: ReturnType<typeof setTimeout> | undefined;
    const read = () => {
      const found = [...root.querySelectorAll<HTMLElement>(".panel > .card-title:first-child, .panel > .row-head:first-child .card-title, .stack-lg > .page-head .card-title, .mdl-h")]
        // Une section repliée ou masquée n'a pas de place où aller.
        .filter((el) => el.offsetParent && !el.closest("details:not([open])"))
        .map((el) => ({ el, text: (el.firstChild?.textContent ?? "").replace(/[\s(:]+$/, "").trim() }))
        .filter((e, i, all) => e.text && all.findIndex((x) => x.text === e.text) === i);
      setList((cur) => (cur.length === found.length && cur.every((c, i) => c.el === found[i]!.el && c.text === found[i]!.text) ? cur : found));
    };
    read();
    const seen = new MutationObserver(() => {
      clearTimeout(t);
      t = setTimeout(read, 150);
    });
    seen.observe(root, { childList: true, subtree: true });
    return () => {
      seen.disconnect();
      clearTimeout(t);
    };
  }, []);
  const go = (el: HTMLElement) => {
    const calm = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    const target = el.closest<HTMLElement>(".panel") ?? el;
    target.style.scrollMarginTop = "12px";
    target.scrollIntoView({ behavior: calm ? "auto" : "smooth", block: "start" });
    // Le clavier reprend dans la section, pas dans la rangée de liens.
    if (!target.hasAttribute("tabindex")) target.tabIndex = -1;
    target.focus({ preventScroll: true });
  };
  return (
    <>
      {list.length >= 5 && (
        <nav className="section-nav" aria-label={tr("Sections de cet onglet")}>
          {list.map((e) => (
            <button key={e.text} type="button" onClick={() => go(e.el)}>
              {e.text}
            </button>
          ))}
        </nav>
      )}
      <div ref={box} className="section-body">{children}</div>
    </>
  );
}
