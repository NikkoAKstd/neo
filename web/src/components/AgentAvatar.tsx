"use client";

import { useEffect, useMemo, useState } from "react";
import { AVATAR_EVENT, specOf } from "@/lib/agents";
import { GRID, backdrop, defaultSpec, pixels, type AvatarSpec } from "@/lib/pixels";

/** Le personnage en pixel art d'une spécification (SVG net à toute taille). */
export function PixelFace({ spec, size = 20 }: { spec: AvatarSpec; size?: number }) {
  const px = useMemo(() => pixels(spec), [spec]);
  return (
    <svg width={size} height={size} viewBox={`0 0 ${GRID} ${GRID}`} shapeRendering="crispEdges" aria-hidden="true" style={{ display: "block" }}>
      <rect width={GRID} height={GRID} fill={backdrop(spec)} fillOpacity="0.2" />
      {px.map((p) => (
        <rect key={`${p.x},${p.y}`} x={p.x} y={p.y} width="1" height="1" fill={p.c} />
      ))}
    </svg>
  );
}

/** Le personnage choisi pour un agent (le sien par défaut en attendant), relu quand on en change. */
export function useAvatar(agent: string): AvatarSpec {
  const [spec, setSpec] = useState<AvatarSpec>(() => defaultSpec(agent));
  useEffect(() => {
    let off = false;
    const load = () => void specOf(agent).then((s) => !off && setSpec(s));
    load();
    const on = (e: Event) => (e as CustomEvent<string>).detail === agent && load();
    window.addEventListener(AVATAR_EVENT, on);
    return () => {
      off = true;
      window.removeEventListener(AVATAR_EVENT, on);
    };
  }, [agent]);
  return spec;
}

/**
 * L'avatar d'un agent : son personnage en pixel art. `status` pose une pastille en bas à droite (`live` : un tour
 * est en cours ; `unread` : quelque chose à lire).
 */
export function AgentAvatar({ name, size = 20, status }: { name?: string; displayName?: string; size?: number; status?: "live" | "unread" }) {
  const agent = name || "default";
  const spec = useAvatar(agent);
  return (
    <span className="avatar" style={{ width: size, height: size }} aria-hidden="true">
      <PixelFace spec={spec} size={size} />
      {status && <span className={`avatar-dot ${status}`} />}
    </span>
  );
}
