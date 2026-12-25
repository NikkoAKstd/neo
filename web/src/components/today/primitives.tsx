"use client";

import { tr } from "@/lib/i18n";
import type { ReactNode } from "react";

/** Choix unique en pastilles jointes (période, mesure, vue…). */
export function Seg<T extends string>({ label, value, options, onChange, size = "md" }: { label: string; value: T; options: Array<{ value: T; label: string; disabled?: boolean }>; onChange: (v: T) => void; size?: "sm" | "md" }) {
  return (
    <div className={`seg${size === "sm" ? " sm" : ""}`} role="radiogroup" aria-label={label}>
      {options.map((o) => (
        <button key={o.value} type="button" role="radio" aria-checked={value === o.value} disabled={o.disabled} onClick={() => onChange(o.value)}>
          {o.label}
        </button>
      ))}
    </div>
  );
}

/** Choix multiple en pastilles (filtres). Liste vide = « tout ». */
export function ChipSet({ label, options, value, onChange, empty }: { label: string; options: Array<{ value: string; label: string }>; value: string[]; onChange: (v: string[]) => void; empty?: string }) {
  return (
    <div className="chipset" role="group" aria-label={label}>
      {options.length === 0 && <span className="muted small">{empty ?? tr("Aucune option.")}</span>}
      {options.map((o) => {
        const on = value.includes(o.value);
        return (
          <button key={o.value} type="button" className={`chip${on ? " on" : ""}`} aria-pressed={on} onClick={() => onChange(on ? value.filter((x) => x !== o.value) : [...value, o.value])}>
            {o.label}
          </button>
        );
      })}
      {value.length > 0 && (
        <button type="button" className="chip clear" onClick={() => onChange([])}>
          {tr("Tout afficher")}
        </button>
      )}
    </div>
  );
}

export function Check({ label, checked, onChange }: { label: string; checked: boolean; onChange: (v: boolean) => void }) {
  return (
    <label className="check">
      <input type="checkbox" checked={checked} onChange={(e) => onChange(e.target.checked)} />
      {label}
    </label>
  );
}

export function Row({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="wset-row">
      <span className="form-label">{label}</span>
      {children}
    </div>
  );
}
