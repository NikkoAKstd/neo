"use client";

import { useEffect, useRef, useState, type ReactNode } from "react";
import { tr } from "@/lib/i18n";
import { Icon } from "./Icon";

/** Modes d'approbation et vitesses de la barre du composer (conversation et salon). */
export const APPROVAL_MODES = [
  { value: "manual", label: tr("Autonomie : demander") },
  { value: "smart", label: tr("Autonomie : équilibrée") },
  { value: "off", label: tr("Autonomie : libre") },
] as const;

/** Les mêmes niveaux, sans le préfixe « Autonomie : » (la ligne du menu le porte déjà). */
export const APPROVAL_LEVELS = [
  { value: "manual", label: tr("Demander") },
  { value: "smart", label: tr("Équilibrée") },
  { value: "off", label: tr("Libre") },
] as const;

export const APPROVAL_HELP = tr("Autonomie. Demander : une carte d'accord pour chaque action à risque. Équilibrée : seules les actions risquées demandent. Libre : aucune carte (le plancher de sécurité reste actif).");

export const SPEEDS = [
  { value: "normal", label: tr("Normal") },
  { value: "fast", label: tr("Rapide") },
] as const;

/** Sélecteur discret de la barre du composer : texte sobre, chevron dessiné, liste native (accessible). */
export function BarSelect({ label, title, value, options, disabled, onChange, className }: {
  label: string;
  title: string;
  value: string;
  options: ReadonlyArray<{ value: string; label: string }>;
  disabled?: boolean;
  onChange: (v: string) => void;
  className?: string;
}) {
  return (
    <span className={`bar-select-wrap${className ? ` ${className}` : ""}`}>
      <select className="bar-select" value={value} disabled={disabled} aria-label={label} title={title} onChange={(e) => onChange(e.target.value)}>
        {options.map((o) => (
          <option key={o.value} value={o.value}>
            {o.label}
          </option>
        ))}
      </select>
      <Icon name="chevronDown" size={13} />
    </span>
  );
}

/** Ouverture d'un menu du composer : clic extérieur et Échap referment, le focus entre dans le menu puis revient au bouton. */
export function useBarMenu(disabled?: boolean) {
  const [open, setOpen] = useState(false);
  const wrap = useRef<HTMLSpanElement>(null);
  const was = useRef(false);
  useEffect(() => {
    if (!open) {
      if (was.current) wrap.current?.querySelector<HTMLElement>(":scope > button")?.focus({ preventScroll: true });
      was.current = false;
      return;
    }
    was.current = true;
    const first = wrap.current?.querySelector<HTMLElement>(".bar-menu input, .bar-menu button:not(:disabled), .bar-menu select:not(:disabled)");
    first?.focus({ preventScroll: true });
    const away = (e: PointerEvent) => {
      const t = e.target as Element | null;
      // La jauge d'effort ouvre sa glissière dans <body> (portail) : un clic dedans ne ferme pas le menu.
      if (t && (wrap.current?.contains(t) || t.closest?.(".gauge-pop"))) return;
      was.current = false;
      setOpen(false);
    };
    const key = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !document.querySelector(".gauge-pop")) setOpen(false);
    };
    document.addEventListener("pointerdown", away);
    document.addEventListener("keydown", key);
    return () => {
      document.removeEventListener("pointerdown", away);
      document.removeEventListener("keydown", key);
    };
  }, [open]);
  useEffect(() => {
    if (disabled) setOpen(false);
  }, [disabled]);
  // Flèches haut/bas : d'une ligne à l'autre (boutons et listes), comme un menu.
  const onKeyDown = (e: React.KeyboardEvent) => {
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    const items = Array.from(wrap.current?.querySelectorAll<HTMLElement>(".bar-menu button:not(:disabled), .bar-menu select:not(:disabled)") ?? []);
    const i = items.indexOf(document.activeElement as HTMLElement);
    if (i < 0 && e.key === "ArrowUp") return;
    e.preventDefault();
    items[(i + (e.key === "ArrowDown" ? 1 : items.length - 1)) % items.length]?.focus();
  };
  return { open, setOpen, wrap, onKeyDown };
}

/**
 * Le bouton « + » du composer (comme dans l'app Claude) : ce qu'on AJOUTE à la conversation : fichiers, images,
 * documents, et les modes du tour (plan). Les réglages du modèle sont sous la pastille du modèle (`SettingsMenu`).
 * `children` reçoit `close` pour refermer le menu après une action.
 */
export function PlusMenu({ title, disabled, children }: { title: string; disabled?: boolean; children: (close: () => void) => ReactNode }) {
  const { open, setOpen, wrap, onKeyDown } = useBarMenu(disabled);
  return (
    <span className="plus-wrap" ref={wrap} onKeyDown={onKeyDown}>
      <button type="button" data-tour="plus-menu" className={`plus-btn${open ? " open" : ""}`} aria-haspopup="menu" aria-expanded={open} aria-label={title} title={title} disabled={disabled} onClick={() => setOpen((o) => !o)}>
        <Icon name="plus" size={18} />
      </button>
      {open && (
        <div className="plus-menu bar-menu" role="menu">
          {children(() => setOpen(false))}
        </div>
      )}
    </span>
  );
}

/**
 * La pastille du composer : le modèle (et l'effort, s'il y en a un), comme « Sonnet 5.5 Moyen » dans l'app Claude.
 * Elle ouvre les réglages de ce que fait le modèle : modèle, effort, vitesse, autonomie. `alert` : un repère
 * (autonomie « libre », sans carte d'accord) reste visible sans ouvrir le menu.
 */
export function SettingsMenu({ label, effort, fast, fan, alert, title, children }: {
  label: string;
  effort?: string;
  /** Mode rapide actif : un éclair reste visible sans ouvrir le menu. */
  fast?: boolean;
  /** Mode de dispersion actif : son nom, dit par une icône. */
  fan?: string;
  alert?: string;
  title: string;
  children: (close: () => void) => ReactNode;
}) {
  const { open, setOpen, wrap, onKeyDown } = useBarMenu();
  return (
    <span className="plus-wrap model-wrap" ref={wrap} onKeyDown={onKeyDown}>
      <button type="button" className={`model-pill${open ? " open" : ""}`} aria-haspopup="dialog" aria-expanded={open} title={title} onClick={() => setOpen((o) => !o)}>
        <span className="pill-name">{label}</span>
        {effort && <span className="pill-effort">{effort}</span>}
        {fast && (
          <span className="pill-fast" role="img" aria-label={tr("Mode rapide")} title={tr("Mode rapide")}>
            <Icon name="bolt" size={12} />
          </span>
        )}
        {fan && (
          <span className="pill-fan" role="img" aria-label={fan} title={fan}>
            <Icon name="matrix" size={14} />
          </span>
        )}
        {alert && <span className="pill-alert" role="img" aria-label={alert} title={alert} />}
        <Icon name="chevronDown" size={13} />
      </button>
      {open && (
        <div className="plus-menu bar-menu model-menu" role="dialog" aria-label={title}>
          {children(() => setOpen(false))}
        </div>
      )}
    </span>
  );
}

/** Une ligne du menu « + » : une action (`onClick`) ou, avec `checked`, un interrupteur. */
export function PlusItem({ icon, label, hint, title, checked, disabled, onClick }: {
  icon: Parameters<typeof Icon>[0]["name"];
  label: string;
  /** Précision sous le libellé (ce qu'on peut joindre, par exemple). */
  hint?: string;
  title?: string;
  checked?: boolean;
  disabled?: boolean;
  onClick: () => void;
}) {
  const sw = checked !== undefined;
  return (
    <button type="button" className="plus-item" role={sw ? "menuitemcheckbox" : "menuitem"} aria-checked={sw ? checked : undefined} title={title} disabled={disabled} onClick={onClick}>
      <Icon name={icon} size={16} />
      <span className="plus-label">
        {label}
        {hint && <small className="plus-hint">{hint}</small>}
      </span>
      {sw && <span className="plus-switch" aria-hidden="true" />}
    </button>
  );
}

/** Une ligne « libellé + réglage » du menu « + ». */
export function PlusRow({ label, children }: { label?: string; children: ReactNode }) {
  return (
    <div className="plus-row">
      {label && <span className="plus-lab">{label}</span>}
      {children}
    </div>
  );
}
