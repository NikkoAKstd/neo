"use client";

import { tr } from "@/lib/i18n";
import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState, type KeyboardEvent, type PointerEvent } from "react";
import { createPortal } from "react-dom";
import { EFFORT_HINTS, EFFORT_STEPS, effortLabel, effortRank, effortSteps, nearestEffort } from "@/lib/models";
import { fxColors } from "@/lib/effortFx";
import { EffortFx, useFx } from "./EffortFx";
import { Switch } from "./settings/common";

/** Des barres de plus en plus hautes : `rank` allumées sur `count`. */
function Bars({ rank, count = EFFORT_STEPS.length }: { rank: number; count?: number }) {
  return (
    <span className="gauge-bars" aria-hidden="true">
      {Array.from({ length: count }, (_, i) => (
        <i key={i} className={i < rank ? "on" : ""} style={{ ["--i" as string]: i }} />
      ))}
    </span>
  );
}

const WIDTH = 384;

/**
 * Sélecteur d'effort de raisonnement. Il n'offre que les niveaux du modèle (`levels`, donnés par le serveur) :
 * chacun a son cran, son texte et son allure. « Automatique » laisse Neo prendre `auto`, le niveau médian.
 * Le niveau ne part qu'au relâchement ou à la touche, jamais en rafale pendant le glissement.
 */
export function EffortGauge({ value, disabled, levels, auto, autoHint, onChange }: {
  /** Niveau choisi ; vide : automatique. */
  value: string;
  disabled?: boolean;
  /** Niveaux du modèle, du plus bas au plus haut ; `[]` : il ne raisonne pas ; absent : inconnus. */
  levels?: string[] | null;
  /** Le niveau que Neo prend sans choix. */
  auto?: string | null;
  /** Ce que fait « Automatique », quand ce n'est pas le niveau médian d'un modèle. */
  autoHint?: string;
  /** Vide : retour à l'automatique. */
  onChange: (level: string) => void;
}) {
  const [open, setOpen] = useState(false);
  const [draft, setDraft] = useState<number | null>(null);
  const [pos, setPos] = useState<{ left: number; bottom: number } | null>(null);
  const btn = useRef<HTMLButtonElement>(null);
  const pop = useRef<HTMLDivElement>(null);
  const track = useRef<HTMLDivElement>(null);
  const id = useId();
  const fx = useFx();

  const steps = effortSteps(levels);
  const fixed = steps.length === 0;
  const isAuto = value === "";
  // Un niveau choisi pour un autre modèle devient le plus proche de celui-ci, comme le fait le serveur.
  const applied = nearestEffort(isAuto ? (auto ?? "") : value, steps);
  const current = applied ? steps.indexOf(applied) : -1;
  const at = draft ?? current;
  const level = steps[at] ?? "none";
  // Automatique sans niveau annoncé : rien n'est envoyé, le modèle garde le sien.
  const own = isAuto && draft === null && applied === null;
  const moved = !isAuto && draft === null && applied !== null && effortRank(applied) !== effortRank(value);

  const place = useCallback(() => {
    const r = btn.current?.getBoundingClientRect();
    if (!r) return;
    const width = Math.min(WIDTH, window.innerWidth - 16);
    setPos({ left: Math.max(8, Math.min(r.left, window.innerWidth - width - 8)), bottom: window.innerHeight - r.top + 8 });
  }, []);
  useLayoutEffect(() => {
    if (open) place();
  }, [open, place]);

  useEffect(() => {
    if (!open) return;
    const away = (e: Event) => {
      const t = e.target as Node;
      if (!pop.current?.contains(t) && !btn.current?.contains(t)) setOpen(false);
    };
    document.addEventListener("pointerdown", away);
    window.addEventListener("resize", place);
    return () => {
      document.removeEventListener("pointerdown", away);
      window.removeEventListener("resize", place);
    };
  }, [open, place]);
  useEffect(() => {
    if (open) track.current?.focus({ preventScroll: true });
  }, [open, pos !== null]);
  useEffect(() => {
    if (disabled) setOpen(false);
  }, [disabled]);

  const commit = (i: number) => {
    setDraft(null);
    const next = steps[i];
    if (next && (isAuto || next !== value)) onChange(next);
  };
  const stepAt = (e: PointerEvent) => {
    const box = track.current?.getBoundingClientRect();
    if (!box) return Math.max(0, current);
    const x = (e.clientX - box.left) / box.width;
    return Math.min(steps.length - 1, Math.max(0, Math.floor(x * steps.length)));
  };
  const onKey = (e: KeyboardEvent) => {
    const step = { ArrowRight: 1, ArrowUp: 1, ArrowLeft: -1, ArrowDown: -1 }[e.key];
    const to = step ? at + step : e.key === "Home" ? 0 : e.key === "End" ? steps.length - 1 : null;
    if (to === null) return;
    e.preventDefault();
    commit(Math.min(steps.length - 1, Math.max(0, to)));
  };
  const onPopKey = (e: KeyboardEvent) => {
    if (e.key !== "Escape" && !(e.key === "Enter" && e.target === track.current)) return;
    e.preventDefault();
    e.stopPropagation();
    setOpen(false);
    btn.current?.focus();
  };

  const name = fixed ? tr("Aucun") : isAuto ? tr("Automatique") : effortLabel(applied ?? value);
  return (
    <>
      <button
        ref={btn}
        type="button"
        className={`gauge-btn${open ? " open" : ""}${isAuto || fixed ? " off" : ""}`}
        disabled={disabled || fixed}
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-controls={open ? id : undefined}
        aria-label={tr("Effort de raisonnement : {0}", name)}
        title={fixed ? tr("Ce modèle ne raisonne pas : il n'a pas d'effort à régler.") : tr("Effort de raisonnement (envoyé au fournisseur)")}
        onClick={() => setOpen((o) => !o)}
      >
        {!fixed && <Bars rank={level === "none" ? 0 : at + 1} count={steps.length} />}
        <span className="gauge-name">{name}</span>
      </button>
      {open &&
        pos &&
        createPortal(
          <div ref={pop} id={id} role="dialog" aria-label={tr("Effort de raisonnement")} className="gauge-pop" style={{ left: pos.left, bottom: pos.bottom, width: WIDTH }} onKeyDown={onPopKey}>
            <div className="gauge-head">
              <span className="gauge-title">{tr("Effort de raisonnement")}</span>
              <span className="gauge-level" key={own ? "own" : level}>
                {own ? tr("Automatique") : effortLabel(level)}
              </span>
            </div>
            <div
              ref={track}
              className={`gauge-track${isAuto && draft === null ? " auto" : ""}`}
              role="slider"
              tabIndex={0}
              aria-label={tr("Effort de raisonnement")}
              aria-valuemin={0}
              aria-valuemax={steps.length - 1}
              aria-valuenow={Math.max(0, at)}
              aria-valuetext={own ? tr("Automatique") : effortLabel(level)}
              style={{ ["--n" as string]: steps.length, ["--share" as string]: (at + 1) / steps.length, ["--fx" as string]: fxColors(fx)[2] }}
              onKeyDown={onKey}
              onPointerDown={(e) => {
                e.currentTarget.setPointerCapture(e.pointerId);
                setDraft(stepAt(e));
              }}
              onPointerMove={(e) => {
                if (draft !== null) setDraft(stepAt(e));
              }}
              onPointerUp={(e) => commit(stepAt(e))}
              onPointerCancel={() => setDraft(null)}
            >
              <div className="gauge-bar">
                <EffortFx style={fx.style} colors={fxColors(fx)} level={level} share={(at + 1) / steps.length} />
                <span className="gauge-edge" />
              </div>
              <div className="gauge-steps" aria-hidden="true">
                {steps.map((s, i) => (
                  <span key={s} className={i === at ? "on" : ""}>
                    {effortLabel(s)}
                  </span>
                ))}
              </div>
            </div>
            <p className="gauge-hint" role="status">
              {moved
                ? tr("Ce modèle n'a pas « {0} » : « {1} » est le niveau le plus proche.", effortLabel(value).toLowerCase(), effortLabel(level).toLowerCase())
                : own
                  ? tr("Le modèle réfléchit comme il est réglé d'origine. Choisissez un niveau pour en imposer un.")
                  : EFFORT_HINTS[level]}
            </p>
            <div className="gauge-auto">
              <div>
                <div>{tr("Automatique")}</div>
                <div className="muted small">
                  {autoHint ??
                    (!auto
                      ? tr("Neo ne demande rien : le modèle garde son propre niveau.")
                      : levels
                      ? tr("Neo prend le niveau médian du modèle : {0}.", effortLabel(auto).toLowerCase())
                      : tr("Les niveaux de ce modèle sont inconnus : Neo demande « faible »."))}
                </div>
              </div>
              <Switch on={isAuto} label={tr("Effort automatique")} onChange={(on) => onChange(on ? "" : (steps[Math.max(0, current)] ?? "low"))} />
            </div>
          </div>,
          document.body,
        )}
    </>
  );
}

export { Bars as EffortBars };
