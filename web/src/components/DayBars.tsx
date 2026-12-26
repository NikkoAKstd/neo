"use client";

import { ticked } from "@/lib/daily";

export type DayBar = { key: string; label: string; title: string; value: number; out?: number };

/** Barres par jour (ou par semaine) : `value` en accent, `out` empilé au-dessus. Les jours vides gardent leur place. */
export function DayBars({ bars, label, small }: { bars: DayBar[]; label: string; small?: boolean }) {
  const max = Math.max(Number.MIN_VALUE, ...bars.map((b) => b.value + (b.out ?? 0)));
  return (
    <div className={`bars${small ? " small" : ""}${bars.length > 14 ? " dense" : ""}`} role="img" aria-label={label} tabIndex={0}>
      {bars.map((b, i) => (
        <div key={b.key} className="bar-col" title={b.title}>
          <div className="bar-stack">
            {(b.out ?? 0) > 0 && <span className="bar-out" style={{ height: `${((b.out ?? 0) / max) * 100}%` }} />}
            {b.value > 0 && <span className="bar-in" style={{ height: `${(b.value / max) * 100}%` }} />}
          </div>
          <span className="bar-day">{ticked(i, bars.length, bars.length > 14 ? 5 : 8) ? b.label : "\u00a0"}</span>
        </div>
      ))}
    </div>
  );
}
