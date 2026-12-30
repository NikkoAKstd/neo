"use client";

import { agentName } from "@/lib/agentName";
import { tr } from "@/lib/i18n";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { profileColor } from "@/lib/profileColor";
import type { Project } from "@/lib/projects";
import type { Profile } from "@/lib/settings";
import { Icon } from "./Icon";
import { AgentAvatar } from "./AgentAvatar";

export function ProfileDot({ name, size = 8 }: { name?: string; size?: number }) {
  return <span className="pdot" style={{ width: size, height: size, background: profileColor(name) }} aria-hidden="true" />;
}

export type SwitchItem = { key: string; label: string; detail?: string; dot?: string; current?: boolean };

/**
 * Petit sélecteur sous le titre de la conversation : un bouton (pastille éventuelle, libellé, chevron) et une liste
 * flottante. Commun au profil et au projet, pour que les deux se manient pareil.
 */
function Switch({ kind, label, dot, title, note, items, disabled, onPick }: {
  /** Ce que le bouton règle (« Profil », « Projet ») : dit en toutes lettres, pas seulement en infobulle. */
  kind: string;
  label: string;
  dot?: string;
  title: string;
  note: string;
  items: SwitchItem[];
  disabled?: boolean;
  onPick: (key: string) => void;
}) {
  const [open, setOpen] = useState(false);
  const [pos, setPos] = useState<{ left: number; top: number } | null>(null);
  const btn = useRef<HTMLButtonElement>(null);
  const pop = useRef<HTMLDivElement>(null);

  useLayoutEffect(() => {
    if (!open) return;
    const r = btn.current?.getBoundingClientRect();
    if (r) setPos({ left: Math.max(8, Math.min(r.left, window.innerWidth - 268)), top: r.bottom + 6 });
  }, [open]);
  useEffect(() => {
    if (!open) return;
    const away = (e: Event) => {
      const t = e.target as Node;
      if (!pop.current?.contains(t) && !btn.current?.contains(t)) setOpen(false);
    };
    const esc = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        setOpen(false);
        btn.current?.focus();
      }
    };
    document.addEventListener("pointerdown", away);
    document.addEventListener("keydown", esc);
    return () => {
      document.removeEventListener("pointerdown", away);
      document.removeEventListener("keydown", esc);
    };
  }, [open]);

  return (
    <>
      <button ref={btn} type="button" className="pswitch" aria-haspopup="menu" aria-expanded={open} disabled={disabled} title={title} onClick={() => setOpen((o) => !o)}>
        <span className="pswitch-k">{kind}</span>
        {dot !== undefined && <AgentAvatar name={dot} size={18} />}
        <span>{label}</span>
        <Icon name="chevronDown" size={12} />
      </button>
      {open &&
        pos &&
        createPortal(
          <div ref={pop} role="menu" aria-label={title} className="ppop" style={{ left: pos.left, top: pos.top }}>
            <div className="ppop-note">{note}</div>
            {items.map((it) => (
              <button
                key={it.key}
                type="button"
                role="menuitem"
                className={`ppop-item${it.current ? " current" : ""}`}
                onClick={() => {
                  setOpen(false);
                  if (!it.current) onPick(it.key);
                }}
              >
                {it.dot !== undefined && <AgentAvatar name={it.dot} displayName={it.label} size={22} />}
                <span className="ppop-name">{it.label}</span>
                {it.detail && <span className="ppop-model">{it.detail}</span>}
                {it.current && <Icon name="check" size={14} />}
              </button>
            ))}
          </div>,
          document.body,
        )}
    </>
  );
}

/**
 * Le profil de la conversation sous son titre : pastille de couleur et nom. Un clic liste les profils. Dans une
 * conversation ouverte, en choisir un ouvre une NOUVELLE conversation dans ce profil (le profil d'une session ne
 * change pas) ; avant le premier message (`pending`), il règle le profil de la conversation à venir. Absent quand il
 * n'y a qu'un profil.
 */
export function ProfileSwitch({ current, profiles, disabled, pending, onPick }: { current: string; profiles: Profile[]; disabled?: boolean; /** Pas encore de session : choisir un agent règle celui de la conversation à venir. */ pending?: boolean; onPick: (name: string) => void }) {
  if (profiles.length < 2) return null;
  const name = current || "default";
  return (
    <Switch
      kind={tr("Agent")}
      label={agentName(name, profiles.find((p) => p.name === name)?.display_name)}
      dot={name}
      title={pending ? tr("Agent de la prochaine conversation") : tr("Agent de cette conversation")}
      note={pending ? tr("Agent de la conversation :") : tr("Ouvrir une nouvelle conversation dans :")}
      disabled={disabled}
      items={profiles.map((p) => ({ key: p.name, label: agentName(p.name, p.display_name), detail: p.model, dot: p.name, current: p.name === name }))}
      onPick={onPick}
    />
  );
}

/**
 * Le projet de la conversation à venir : la session s'ouvrira dans son dossier. Absent quand le profil n'a aucun
 * projet doté d'un dossier.
 */
export function ProjectSwitch({ current, projects, disabled, onPick }: { current: string | null; projects: Project[]; disabled?: boolean; onPick: (project: Project | null) => void }) {
  if (projects.length === 0) return null;
  const sel = projects.find((p) => p.id === current);
  return (
    <Switch
      kind={tr("Projet")}
      label={sel?.name ?? tr("aucun")}
      title={tr("Projet de la prochaine conversation")}
      note={tr("Ranger la conversation dans :")}
      disabled={disabled}
      items={[
        { key: "", label: tr("Aucun projet"), current: !sel },
        ...projects.map((p) => ({ key: p.id, label: p.name, detail: p.shared ? tr("partagé") : undefined, current: p.id === sel?.id })),
      ]}
      onPick={(id) => onPick(projects.find((p) => p.id === id) ?? null)}
    />
  );
}
