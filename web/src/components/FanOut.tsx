"use client";

import { useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { fmtDuration } from "@/lib/duration";
import { CELL, FAN_NAME, cellRows, drawCells, drawRain, fanActive, fanCounts, fanList, type FanAgent, type FanRun, type FanStatus } from "@/lib/fanOut";
import { tr } from "@/lib/i18n";
import { formatTokens } from "@/lib/models";
import { modelOptions, type FanLimits } from "@/lib/settings";
import { Icon } from "./Icon";

type Rgb = [number, number, number];
type Paint = (c: CanvasRenderingContext2D, o: { w: number; h: number; dt: number; dark: boolean }) => boolean | void;

const rgbOf = (color: string): Rgb => (color.match(/[\d.]+/g) ?? ["0", "0", "0"]).slice(0, 3).map(Number) as Rgb;

/**
 * Un canevas animé, net sur tout écran, arrêté hors de vue. `paint` rend `false` quand il n'a plus rien à animer (le
 * prochain changement de `wake` le relance). La couleur du texte du canevas, donnée par le style, dit le fond (clair ou
 * sombre). Mouvement réduit : une seule image par réveil.
 */
function useCanvas(ref: RefObject<HTMLCanvasElement | null>, paint: Paint, wake: unknown): void {
  const cb = useRef(paint);
  cb.current = paint;
  const kick = useRef<() => void>(() => undefined);
  useEffect(() => {
    const cv = ref.current;
    const c = cv?.getContext("2d");
    if (!cv || !c) return;
    const calm = window.matchMedia("(prefers-reduced-motion: reduce)");
    let raf = 0;
    let last = 0;
    let seen = true;
    const frame = (dt: number): boolean => {
      const [w, h] = [cv.clientWidth, cv.clientHeight];
      const dpr = Math.min(2, window.devicePixelRatio || 1);
      if (cv.width !== Math.round(w * dpr) || cv.height !== Math.round(h * dpr)) {
        cv.width = Math.round(w * dpr);
        cv.height = Math.round(h * dpr);
      }
      c.setTransform(dpr, 0, 0, dpr, 0, 0);
      c.clearRect(0, 0, w, h);
      const ground = rgbOf(getComputedStyle(cv).color);
      return cb.current(c, { w, h, dt, dark: ground[0] + ground[1] + ground[2] < 384 }) !== false;
    };
    const loop = (at: number) => {
      const more = frame(last ? Math.min(0.05, (at - last) / 1000) : 0);
      last = at;
      raf = more && seen ? requestAnimationFrame(loop) : 0;
    };
    kick.current = () => {
      if (calm.matches) return void frame(10);
      if (raf || !seen) return;
      last = 0;
      raf = requestAnimationFrame(loop);
    };
    const eye = new IntersectionObserver((es) => {
      seen = es[es.length - 1]?.isIntersecting ?? true;
      kick.current();
    });
    eye.observe(cv);
    kick.current();
    return () => {
      cancelAnimationFrame(raf);
      eye.disconnect();
      kick.current = () => undefined;
    };
  }, [ref]);
  useEffect(() => kick.current(), [wake]);
}

/** Ce que le serveur permet ; `null` : pas proposé (coupé dans la configuration, outils arrêtés) ou encore inconnu. */
export function useFanLimits(ready: boolean): FanLimits | null {
  const [l, setL] = useState<FanLimits | null>(null);
  useEffect(() => {
    if (!ready) return;
    let on = true;
    modelOptions()
      .then((r) => on && setL(r.fan_out ?? null))
      .catch(() => undefined);
    return () => {
      on = false;
    };
  }, [ready]);
  return l;
}

/**
 * L'interrupteur, sous l'effort dans les réglages du modèle. Au repos, quelques signes éteints ; survolé, une bruine ;
 * activé, une vague traverse la carte, puis il pleut derrière le bouton.
 */
export function FanToggle({ on, limits, disabled, onChange }: { on: boolean; limits: FanLimits; disabled?: boolean; onChange: (on: boolean) => void }) {
  const cv = useRef<HTMLCanvasElement>(null);
  const [hover, setHover] = useState(false);
  const s = useRef({ t: 4, power: on ? 1 : 0, wave: 9, was: on });
  if (s.current.was !== on) {
    s.current.was = on;
    s.current.wave = on ? 0 : 9;
  }
  useCanvas(
    cv,
    (c, { w, h, dt, dark }) => {
      const k = s.current;
      const goal = on ? 1 : hover ? 0.35 : 0;
      k.power += (goal - k.power) * (1 - Math.exp(-dt * 5));
      k.wave += dt;
      k.t += dt * (0.12 + k.power * 0.88);
      // La vague part de l'interrupteur, à droite, et gagne la gauche ; ensuite le texte garde le calme.
      const front = 1.25 - k.wave * 1.5;
      const mask = (x: number) => {
        const u = x / w;
        const rest = (u - 0.52) / 0.3;
        return Math.max(rest, front > -0.4 ? Math.min(1, 1 - Math.abs(u - front) / 0.35) : 0);
      };
      drawRain(c, { w, h, t: k.t, power: k.power, dark, mask });
    },
    `${on}${hover}`,
  );
  return (
    <button
      type="button"
      role="switch"
      aria-checked={on}
      disabled={disabled}
      className={`fan-toggle${on ? " on" : ""}`}
      title={tr("L'agent peut lancer jusqu'à {0} sous-agents, {1} à la fois, et n'en rapporter que la synthèse. Pour un seul message, écrivez « mode {2} » dedans.", limits.max_agents, limits.concurrency, FAN_NAME)}
      onClick={() => onChange(!on)}
      onPointerEnter={() => setHover(true)}
      onPointerLeave={() => setHover(false)}
    >
      <canvas ref={cv} className="fan-rain" aria-hidden="true" />
      <span className="fan-text">
        <span className="fan-name">{tr("Mode {0}", FAN_NAME)}</span>
        <small>{on ? tr("Il décompose le travail entre plusieurs agents") : tr("Décomposer le travail entre plusieurs agents")}</small>
      </span>
      <span className="plus-switch" aria-hidden="true" />
    </button>
  );
}

const BURST = 1.7;

/**
 * Le passage en mode : une averse part de la pastille du modèle (`from`, 0..1 de la largeur), balaie une seule fois la
 * carte du message et ce qui la surplombe, puis s'efface. Rien au premier affichage, rien si la personne préfère moins de mouvement.
 */
export function FanBurst({ on, from = 0.2 }: { on: boolean; from?: number }) {
  const [run, setRun] = useState(0);
  const was = useRef(on);
  useEffect(() => {
    const start = on && !was.current && !window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    was.current = on;
    if (start) setRun((n) => n + 1);
    if (!on) setRun(0);
  }, [on]);
  return run > 0 ? <Shower key={run} from={from} onEnd={() => setRun(0)} /> : null;
}

function Shower({ from, onEnd }: { from: number; onEnd: () => void }) {
  const cv = useRef<HTMLCanvasElement>(null);
  const t = useRef(0);
  const end = useRef(onEnd);
  end.current = onEnd;
  useCanvas(
    cv,
    (c, { w, h, dt, dark }) => {
      t.current += dt;
      const p = t.current / BURST;
      if (p >= 1) {
        end.current();
        return false;
      }
      const reach = Math.max(from, 1 - from) * w;
      const front = p * 1.5 * reach;
      const fade = Math.min(1, (1 - p) * 2.4);
      const mask = (x: number, y: number) => {
        const d = Math.abs(x - from * w) + (h - y) * 0.5;
        // Au-dessus de la carte, la pluie se perd vers le haut.
        return Math.min(1, (front - d) / 60) * Math.min(1, 1.3 - (front - d) / reach) * Math.min(1, y / (h * 0.6)) * fade;
      };
      drawRain(c, { w, h, t: 6 + t.current * 2.2, power: 1.15, dark, mask });
    },
    0,
  );
  return <canvas ref={cv} className="fan-burst" aria-hidden="true" />;
}

const WORDS: Record<FanStatus, string> = {
  queued: tr("en attente"),
  running: tr("au travail"),
  completed: tr("terminé"),
  failed: tr("échec"),
  error: tr("erreur interne"),
  timeout: tr("temps écoulé"),
  interrupted: tr("interrompu"),
  skipped: tr("non lancé"),
};

/** Une phase : un signe par agent. L'image résume ; le détail, lisible, est dans la liste. */
function Cells({ agents, seed }: { agents: FanAgent[]; seed: number }) {
  const cv = useRef<HTMLCanvasElement>(null);
  const box = useRef<HTMLDivElement>(null);
  const t = useRef(0);
  const [w, setW] = useState(300);
  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    const o = new ResizeObserver(() => setW(el.clientWidth));
    o.observe(el);
    setW(el.clientWidth);
    return () => o.disconnect();
  }, []);
  const kinds = agents.map((a) => a.status);
  useCanvas(
    cv,
    (c, { w: cw, dt, dark }) => {
      t.current += dt;
      const danger = rgbOf(getComputedStyle(cv.current!).outlineColor);
      drawCells(c, { w: cw, agents: kinds, seed, t: t.current, dark, danger });
      return kinds.includes("running");
    },
    kinds.join() + w,
  );
  return (
    <div ref={box} className="fan-cells" style={{ height: cellRows(agents.length, w) * CELL.h }}>
      <canvas ref={cv} aria-hidden="true" />
    </div>
  );
}

export type FanTail = { available: boolean; text: string; truncated: boolean };

/** Le journal d'un agent (ses appels d'outils, ses erreurs), lu à l'ouverture et de nouveau quand son état change. */
function Journal({ id, label, status, load }: { id: string; label: string; status: FanStatus; load: (id: string) => Promise<FanTail> }) {
  const [open, setOpen] = useState(false);
  const [tail, setTail] = useState<FanTail | null>(null);
  const read = useRef(load);
  read.current = load;
  useEffect(() => {
    if (!open) return;
    let on = true;
    read
      .current(id)
      .then((t) => on && setTail(t))
      .catch(() => on && setTail({ available: false, text: "", truncated: false }));
    return () => {
      on = false;
    };
  }, [open, id, status]);
  return (
    <>
      <button type="button" className="btn ghost" aria-expanded={open} aria-label={tr("Journal de l'agent « {0} »", label)} onClick={() => setOpen(!open)}>
        {tr("Journal")}
      </button>
      {open && tail && (
        <pre className="fan-log">
          {tail.available ? `${tail.truncated ? "…\n" : ""}${tail.text}` : tr("Ce journal n'est plus disponible.")}
        </pre>
      )}
    </>
  );
}

/** La dispersion en cours, au-dessus du message : ses phases, ses agents, et de quoi la suspendre ou l'arrêter. */
export function FanPanel({ run, onPause, onStop, onStopAgent, onTail, onClose }: {
  run: FanRun;
  onPause: (paused: boolean) => void;
  onStop: () => void;
  onStopAgent: (id: string) => void;
  onTail: (id: string) => Promise<FanTail>;
  onClose: () => void;
}) {
  const active = fanActive(run);
  const n = fanCounts(run);
  const state = {
    running: tr("{0} au travail, {1} sur {2} terminés", n.running, n.done, n.total),
    paused: tr("En pause : {0} sur {1} terminés", n.done, n.total),
    completed: tr("Terminé : {0} agents sur {1}", n.done, n.total),
    stopped: tr("Arrêté : {0} agents sur {1}", n.done, n.total),
    failed: tr("Aucun agent n'a abouti"),
  }[run.status];
  return (
    <section className={`fan-panel ${run.status}`} aria-label={tr("Mode {0}", FAN_NAME)}>
      <div className="fan-head">
        <Icon name="matrix" size={16} />
        <span className="fan-title" title={run.title}>{run.title}</span>
        <span className="fan-tools">
          {active ? (
            <>
              <button type="button" className="btn ghost" onClick={() => onPause(run.status === "running")}>
                {run.status === "paused" ? tr("Reprendre") : tr("Suspendre")}
              </button>
              <button type="button" className="btn ghost" title={tr("Arrête les agents ; ce qui est déjà fait est rapporté")} onClick={onStop}>
                {tr("Arrêter")}
              </button>
            </>
          ) : (
            <button type="button" className="icon-btn" aria-label={tr("Fermer")} title={tr("Fermer")} onClick={onClose}>
              <Icon name="close" size={15} />
            </button>
          )}
        </span>
      </div>
      <p className="fan-state">
        <span role="status">{state}</span>
        <span className="muted">
          {tr("{0}, {1} jetons", fmtDuration(run.seconds), formatTokens(run.input_tokens + run.output_tokens))}
        </span>
      </p>
      <div className="fan-phases">
        {run.phases.map((p, i) => (
          <div key={p.name} className="fan-phase">
            <span className="fan-phase-name" title={p.name}>{p.name}</span>
            {p.agents.length > 0 ? <Cells agents={p.agents} seed={i} /> : <span className="fan-wait">{active ? tr("à venir") : tr("non lancée")}</span>}
          </div>
        ))}
      </div>
      {run.notes.map((t) => (
        <p key={t} className="fan-note">{t}</p>
      ))}
      <details className="fan-details">
        <summary>{tr("Voir les agents")}</summary>
        <ul>
          {fanList(run).map((a, i) => (
            <li key={a.subagent_id ?? i} className={a.status}>
              <span className="fan-label" title={a.label}>{a.label}</span>
              <span className="fan-word">
                {a.status === "running" && a.last_tool ? a.last_tool : WORDS[a.status]}
                {a.seconds > 0 && `, ${fmtDuration(a.seconds)}`}
              </span>
              {a.status === "running" && a.subagent_id && (
                <button type="button" className="btn ghost" aria-label={tr("Arrêter l'agent « {0} »", a.label)} onClick={() => onStopAgent(a.subagent_id!)}>
                  {tr("Arrêter")}
                </button>
              )}
              {a.subagent_id && <Journal id={a.subagent_id} label={a.label} status={a.status} load={onTail} />}
              {a.why && <p className="fan-why">{a.why}</p>}
            </li>
          ))}
        </ul>
      </details>
    </section>
  );
}
