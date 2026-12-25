"use client";

import { useEffect, useRef, useState } from "react";
import { DEFAULT_FX, FX_EVENT, currentFx, drawFx, fxSpeed, type FxColors, type FxPref, type FxStyle } from "@/lib/effortFx";
import { effortRank } from "@/lib/models";

/** La scène et les couleurs choisies dans Réglages › Apparence, suivies en direct (autres onglets compris). */
export function useFx(): FxPref {
  const [p, setP] = useState<FxPref>(DEFAULT_FX);
  useEffect(() => {
    const read = () => setP(currentFx());
    read();
    window.addEventListener(FX_EVENT, read);
    window.addEventListener("storage", read);
    return () => {
      window.removeEventListener(FX_EVENT, read);
      window.removeEventListener("storage", read);
    };
  }, []);
  return p;
}

/**
 * La barre d'effort dessinée : remplie sur `share` (0..1) de sa largeur, animée selon `level`. Un changement de
 * niveau accélère ou ralentit la scène sans la couper. Hors de l'écran, elle s'arrête. Mouvement réduit : une
 * image fixe, dont la densité dit encore le niveau.
 */
export function EffortFx({ style, colors, level, share = 1 }: { style: FxStyle; colors: FxColors; level: string; share?: number }) {
  const ref = useRef<HTMLCanvasElement>(null);
  const goal = useRef({ level, share, colors });
  goal.current = { level, share, colors };
  const now = useRef({ speed: fxSpeed(level), share, power: effortRank(level) / 6, t: 3 });
  const redraw = useRef<() => void>(() => undefined);

  useEffect(() => {
    const cv = ref.current;
    const c = cv?.getContext("2d");
    if (!cv || !c) return;
    const calm = window.matchMedia("(prefers-reduced-motion: reduce)");
    let raf = 0;
    let last = 0;
    let seen = true;
    const frame = (dt: number) => {
      const s = now.current;
      const g = goal.current;
      const ease = calm.matches ? 1 : 1 - Math.exp(-dt * 8);
      s.speed += (fxSpeed(g.level) - s.speed) * ease;
      s.share += (g.share - s.share) * ease;
      s.power += (effortRank(g.level) / 6 - s.power) * ease;
      if (!calm.matches) s.t += s.speed * dt;
      const w = cv.clientWidth;
      const h = cv.clientHeight;
      const dpr = Math.min(2, window.devicePixelRatio || 1);
      if (cv.width !== Math.round(w * dpr) || cv.height !== Math.round(h * dpr)) {
        cv.width = Math.round(w * dpr);
        cv.height = Math.round(h * dpr);
      }
      c.setTransform(dpr, 0, 0, dpr, 0, 0);
      c.clearRect(0, 0, w, h);
      const fill = w * s.share;
      c.save();
      c.beginPath();
      c.rect(0, 0, fill, h);
      c.clip();
      const ground = (getComputedStyle(cv).color.match(/[\d.]+/g) ?? []).slice(0, 3).map(Number) as [number, number, number];
      drawFx(c, style, w, h, fill, s.t, s.power < 0.02 ? 0 : s.power, g.colors, ground);
      c.restore();
    };
    const loop = (at: number) => {
      frame(last ? Math.min(0.05, (at - last) / 1000) : 0);
      last = at;
      raf = requestAnimationFrame(loop);
    };
    const start = () => {
      cancelAnimationFrame(raf);
      last = 0;
      if (calm.matches) frame(0);
      else if (seen) raf = requestAnimationFrame(loop);
    };
    redraw.current = () => {
      if (calm.matches) frame(0);
    };
    const eye = new IntersectionObserver((es) => {
      seen = es[es.length - 1]?.isIntersecting ?? true;
      start();
    });
    eye.observe(cv);
    start();
    calm.addEventListener("change", start);
    return () => {
      cancelAnimationFrame(raf);
      eye.disconnect();
      calm.removeEventListener("change", start);
    };
  }, [style]);
  useEffect(() => redraw.current(), [level, share, colors]);

  return <canvas ref={ref} className="fx-canvas" aria-hidden="true" />;
}
