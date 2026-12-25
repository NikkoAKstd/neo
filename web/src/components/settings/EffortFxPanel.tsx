"use client";

import { useState } from "react";
import { tr } from "@/lib/i18n";
import { FX_STYLES, applyFx, fxColors, originalColors, type FxColors } from "@/lib/effortFx";
import { effortLabel } from "@/lib/models";
import { EffortFx, useFx } from "../EffortFx";
import { Info } from "../Info";

const TRY = ["low", "medium", "high", "xhigh", "max"];
const PARTS = [tr("Couleur de fond de la scène"), tr("Couleur principale"), tr("Couleur des lumières")];

/** Le choix de la scène du sélecteur d'effort et de ses couleurs : chaque scène tourne à l'effort que l'on essaie. */
export function EffortFxPanel() {
  const fx = useFx();
  const [level, setLevel] = useState("high");
  const name = FX_STYLES.find((s) => s.id === fx.style)?.label ?? "";
  const colors = fxColors(fx);
  const original = originalColors(fx.style);
  const same = (a: FxColors, b: FxColors) => a.join() === b.join();
  const paint = (c: FxColors) => {
    const custom = { ...fx.custom };
    if (same(c, original)) delete custom[fx.style];
    else custom[fx.style] = c;
    applyFx({ ...fx, custom });
  };
  return (
    <section className="panel form" aria-label={tr("Animation de l'effort")}>
      <div className="appearance-row">
        <div>
          <div className="card-title">{tr("Animation de l'effort")} <Info about={tr("Animation de l'effort")}>{tr("La scène du sélecteur d'effort défile plus vite avec le niveau. Essayez un niveau, puis choisissez une scène.")}</Info></div>
        </div>
        <div className="seg" role="radiogroup" aria-label={tr("Niveau à essayer")}>
          {TRY.map((l) => (
            <button key={l} type="button" role="radio" aria-checked={l === level} onClick={() => setLevel(l)}>
              {effortLabel(l)}
            </button>
          ))}
        </div>
      </div>
      <div className="fx-grid" role="radiogroup" aria-label={tr("Style de l'animation")}>
        {FX_STYLES.map((s) => (
          <button key={s.id} type="button" role="radio" aria-checked={s.id === fx.style} className="fx-tile" onClick={() => applyFx({ ...fx, style: s.id })}>
            <span className="fx-demo">
              <EffortFx style={s.id} colors={fxColors(fx, s.id)} level={level} />
            </span>
            <span className="fx-name">{s.label}</span>
          </button>
        ))}
      </div>
      <div className="fx-colors" role="group" aria-label={tr("Couleurs de « {0} »", name)}>
        <span className="card-title">{tr("Couleurs de « {0} »", name)}</span>
        <div className="fx-swatches">
          {PARTS.map((label, i) => (
            <input
              key={label}
              type="color"
              className="color-swatch"
              value={colors[i]}
              aria-label={label}
              title={label}
              onChange={(e) => paint(colors.map((c, j) => (j === i ? e.target.value : c)) as FxColors)}
            />
          ))}
        </div>
        <div className="fx-palettes" role="group" aria-label={tr("Palettes proposées")}>
          {FX_STYLES.map((s) => (
            <button
              key={s.id}
              type="button"
              className="fx-palette"
              aria-pressed={same(colors, s.colors)}
              aria-label={tr("Palette « {0} »", s.label)}
              title={tr("Palette « {0} »", s.label)}
              onClick={() => paint(s.colors)}
            >
              {s.colors.map((c) => (
                <i key={c} style={{ background: c }} />
              ))}
            </button>
          ))}
        </div>
        <button type="button" className="btn ghost sm" disabled={same(colors, original)} onClick={() => paint(original)}>
          {tr("Rétablir")}
        </button>
      </div>
    </section>
  );
}
