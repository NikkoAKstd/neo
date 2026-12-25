"use client";

import { tr } from "@/lib/i18n";
import { useCallback, useEffect, useRef, useState } from "react";
import { findMatches } from "@/lib/find";
import { Icon } from "./Icon";

type Hl = { add(r: Range): void; clear(): void };
type Registry = { set(name: string, h: Hl): void; delete(name: string): void };
const registry = (): Registry | null => (typeof CSS !== "undefined" && "highlights" in CSS ? ((CSS as unknown as { highlights: Registry }).highlights) : null);
const HighlightCtor = (): (new (...r: Range[]) => Hl) | null => ((globalThis as unknown as { Highlight?: new (...r: Range[]) => Hl }).Highlight ?? null);

/** Toutes les occurrences de `q` dans le texte affiché du transcript, sorties d'outils repliées comprises. */
function scan(root: HTMLElement, q: string): Range[] {
  const out: Range[] = [];
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT, {
    acceptNode: (n) => {
      const p = n.parentElement;
      if (!p || p.closest("script,style,.sr-only,[data-nofind]")) return NodeFilter.FILTER_REJECT;
      return NodeFilter.FILTER_ACCEPT;
    },
  });
  for (let n = walker.nextNode(); n; n = walker.nextNode()) {
    const text = n.nodeValue ?? "";
    for (const i of findMatches(text, q)) {
      const r = document.createRange();
      r.setStart(n, i);
      r.setEnd(n, Math.min(text.length, i + q.trim().length));
      out.push(r);
    }
  }
  return out;
}

/**
 * Barre de recherche de la conversation : surligne chaque occurrence (API CSS Custom Highlight), saute de l'une à
 * l'autre et déplie les outils qui contiennent la correspondance. Entrée : suivante ; Maj + Entrée : précédente ;
 * Échap : ferme.
 */
export function FindBar({ root, version, initial = "", onJump, onClose }: {
  root: () => HTMLElement | null;
  version: unknown;
  /** Mot déjà cherché ailleurs (la recherche de la liste) : la barre s'ouvre dessus, sans prendre le focus. */
  initial?: string;
  /** Juste avant d'aller à une occurrence. */
  onJump?: () => void;
  onClose: () => void;
}) {
  const [q, setQ] = useState(initial);
  const settled = useRef(!initial);
  const [cur, setCur] = useState(0);
  const [count, setCount] = useState(0);
  const ranges = useRef<Range[]>([]);
  const input = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (!initial) input.current?.select();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const paint = useCallback((index: number) => {
    const reg = registry();
    const H = HighlightCtor();
    const list = ranges.current;
    if (!reg || !H) return;
    const all = new H();
    const now = new H();
    list.forEach((r, i) => (i === index ? now : all).add(r));
    reg.set("find", all);
    reg.set("find-current", now);
  }, []);

  // Rescanne à chaque frappe et quand la conversation change (un tour qui écrit).
  useEffect(() => {
    const el = root();
    ranges.current = el && q.trim().length >= 2 ? scan(el, q) : [];
    setCount(ranges.current.length);
    setCur((c) => Math.min(c, Math.max(0, ranges.current.length - 1)));
  }, [q, version, root]);

  useEffect(() => {
    paint(cur);
    const r = ranges.current[cur];
    if (!r) return;
    // Déplie les <details> fermés qui contiennent la correspondance, puis la centre.
    for (let n: Node | null = r.startContainer; n; n = n.parentNode) {
      if (n instanceof HTMLDetailsElement && !n.open) n.open = true;
    }
    onJump?.();
    // On arrive dessus d'un coup à l'ouverture ; ensuite, d'une occurrence à l'autre, le défilement se voit.
    r.startContainer.parentElement?.scrollIntoView({ block: "center", behavior: settled.current ? "smooth" : "instant" });
    settled.current = true;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [cur, count, q, paint]);

  useEffect(
    () => () => {
      registry()?.delete("find");
      registry()?.delete("find-current");
    },
    [],
  );

  const go = (d: 1 | -1) => count > 0 && setCur((c) => (c + d + count) % count);
  return (
    <div className="findbar" role="search">
      <Icon name="search" size={15} />
      <input
        ref={input}
        value={q}
        placeholder={tr("Rechercher dans la conversation")}
        aria-label={tr("Rechercher dans la conversation")}
        autoComplete="off"
        spellCheck={false}
        onChange={(e) => {
          setQ(e.target.value);
          setCur(0);
        }}
        onKeyDown={(e) => {
          if (e.key === "Enter") {
            e.preventDefault();
            go(e.shiftKey ? -1 : 1);
          } else if (e.key === "Escape") {
            e.preventDefault();
            onClose();
          }
        }}
      />
      <span className="findbar-count" aria-live="polite">
        {q.trim().length < 2 ? "" : count === 0 ? tr("Aucun résultat") : tr("{0} sur {1}", cur + 1, count)}
      </span>
      <button type="button" className="icon-btn" aria-label={tr("Résultat précédent")} title={tr("Précédent (Maj + Entrée)")} disabled={count === 0} onClick={() => go(-1)}>
        <Icon name="chevronUp" size={15} />
      </button>
      <button type="button" className="icon-btn" aria-label={tr("Résultat suivant")} title={tr("Suivant (Entrée)")} disabled={count === 0} onClick={() => go(1)}>
        <Icon name="chevronDown" size={15} />
      </button>
      <button type="button" className="icon-btn" aria-label={tr("Fermer la recherche")} title={tr("Fermer (Échap)")} onClick={onClose}>
        <Icon name="close" size={15} />
      </button>
    </div>
  );
}
