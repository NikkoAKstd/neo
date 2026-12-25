"use client";

import { tr } from "@/lib/i18n";
import { useEffect, useMemo, useState } from "react";
import type { Item } from "@/lib/conversation";
import { MIN_TURNS, activeTurn, turnLabel } from "@/lib/turnmap";

/**
 * Sommaire au bord du fil : un repère par message de la personne, le tour affiché en or. Un survol donne le début du
 * message, un clic y saute. Caché tant que la conversation est courte ou l'écran étroit.
 */
export function TurnMap({ items, scroller }: { items: Item[]; scroller: () => HTMLElement | null }) {
  const turns = useMemo(() => items.filter((i): i is Extract<Item, { kind: "user" }> => i.kind === "user"), [items]);
  const [active, setActive] = useState(0);

  useEffect(() => {
    const el = scroller();
    if (!el || turns.length < MIN_TURNS) return;
    let raf = 0;
    const update = () => {
      raf = 0;
      // Position de chaque message dans le contenu défilant (et non dans la fenêtre).
      const base = el.getBoundingClientRect().top;
      const tops = turns.map((t) => {
        const n = el.querySelector<HTMLElement>(`[data-turn="${t.id}"]`);
        return n ? n.getBoundingClientRect().top - base + el.scrollTop : 0;
      });
      setActive(activeTurn(tops, el.scrollTop));
    };
    const onScroll = () => {
      if (!raf) raf = requestAnimationFrame(update);
    };
    update();
    el.addEventListener("scroll", onScroll, { passive: true });
    return () => {
      el.removeEventListener("scroll", onScroll);
      if (raf) cancelAnimationFrame(raf);
    };
  }, [turns, scroller]);

  if (turns.length < MIN_TURNS) return null;
  return (
    <nav className="turnmap" aria-label={tr("Sommaire de la conversation")}>
      {turns.map((t, i) => (
        <button
          key={t.id}
          type="button"
          className={`turnmap-tick${i === active ? " on" : ""}`}
          data-label={turnLabel(t.text)}
          aria-label={tr("Aller au message {0} : {1}", i + 1, turnLabel(t.text))}
          aria-current={i === active ? "true" : undefined}
          onClick={() => scroller()?.querySelector(`[data-turn="${t.id}"]`)?.scrollIntoView({ block: "start", behavior: "smooth" })}
        />
      ))}
    </nav>
  );
}
