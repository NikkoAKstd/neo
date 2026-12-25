"use client";

import { tr } from "@/lib/i18n";
import { getArtifact, listVersions, type Artifact } from "@/lib/artifacts";
import { useEffect, useRef, useState } from "react";
import { Icon, type IconName } from "../Icon";

export type Tool<T extends string> = { id: T; label: string; icon: IconName };

/** Le bandeau d'outils d'un éditeur de média : une seule rangée, qui défile sur téléphone (en bas, sous le pouce). */
export function ToolStrip<T extends string>({ tools, value, disabled, label, onPick }: { tools: Tool<T>[]; value: T | null; disabled?: boolean; label: string; onPick: (t: T | null) => void }) {
  const box = useRef<HTMLDivElement>(null);
  const pick = (t: T, el: HTMLElement) => {
    onPick(value === t ? null : t);
    el.scrollIntoView({ block: "nearest", inline: "center" });
  };
  return (
    <div ref={box} className="media-strip" role="toolbar" aria-label={label}>
      {tools.map((t) => (
        <button key={t.id} type="button" className="media-tool" aria-pressed={value === t.id} disabled={disabled} onClick={(e) => pick(t.id, e.currentTarget)}>
          <Icon name={t.icon} size={17} />
          <span>{t.label}</span>
        </button>
      ))}
    </div>
  );
}

/** Un curseur avec sa valeur. */
export function Slider({ label, value, text, min, max, step = 1, disabled, onChange }: { label: string; value: number; text?: string; min: number; max: number; step?: number; disabled?: boolean; onChange: (v: number) => void }) {
  return (
    <label className="media-slider">
      <span>
        {label} <b>{text ?? value}</b>
      </span>
      <input type="range" min={min} max={max} step={step} value={value} disabled={disabled} onChange={(e) => onChange(Number(e.target.value))} />
    </label>
  );
}

/** La plus ancienne version gardée, si ce n'est pas celle qu'on a ouverte : de quoi repartir de l'original après un enregistrement. */
export function useFirstVersion(art: Pick<Artifact, "id" | "version">): { version: number; path: () => Promise<string> } | null {
  const opened = useRef(art.version);
  const [version, setVersion] = useState<number | null>(null);
  const id = art.id;
  useEffect(() => {
    let live = true;
    listVersions(id)
      .then((v) => live && v.length && setVersion(Math.min(...v.map((x) => x.version))))
      .catch(() => undefined); // sans la liste, l'entrée du menu ne s'affiche pas
    return () => {
      live = false;
    };
  }, [id]);
  if (version === null || version >= opened.current) return null;
  return { version, path: async () => (await getArtifact(id, version)).version.content };
}

export const firstVersionLabel = (version: number): string => tr("Repartir de la version {0} (la plus ancienne)", version);
