"use client";

import { useState } from "react";
import { tr } from "@/lib/i18n";
import { humanValue, txt, unitLabel, type Resolved } from "@/lib/configMeta";
import { Icon } from "../Icon";
import { Switch } from "./common";

export type FieldProps = {
  meta: Resolved;
  /** La valeur effective et celle par défaut du serveur. */
  value: unknown;
  def: unknown;
  /** Écrit la valeur ; le serveur la valide et répond par une erreur lisible. */
  onSave: (v: unknown) => void;
  /** Retire la clé de `config.yaml` : la valeur par défaut reprend. */
  onReset: () => void;
  /** Texte accessible du champ (le libellé). */
  label: string;
};

const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);

/** Les champs d'une ligne sur toute la largeur (listes, JSON) passent sous le libellé. */
export const isWide = (m: Resolved) => m.kind === "list" || m.kind === "multi" || m.kind === "json";

function NumberField({ meta, value, def, onSave, onReset, label }: FieldProps) {
  const [text, setText] = useState(value === null || value === undefined ? "" : String(value));
  const [bad, setBad] = useState("");
  const commit = () => {
    const t = text.trim();
    if (t === "") {
      // Un champ vidé rend le défaut quand il est « aucun » (plafond non posé) ; sinon une valeur est requise.
      if (value === null || value === undefined) return;
      if (def === null || def === undefined) return onReset();
      return setBad(tr("Une valeur est requise."));
    }
    const n = Number(t.replace(",", "."));
    if (!Number.isFinite(n)) return setBad(tr("Un nombre est attendu."));
    if (meta.kind === "int" && !Number.isInteger(n)) return setBad(tr("Un nombre entier est attendu."));
    setBad("");
    if (n !== value) onSave(n);
  };
  // L'indication suit ce qu'on tape ; sans saisie valide, la valeur enregistrée.
  const typed = text.trim() === "" ? NaN : Number(text.replace(",", "."));
  const shown = Number.isFinite(typed) ? typed : typeof value === "number" ? value : NaN;
  const hint = shown === 0 && meta.zero ? txt(meta.zero) : humanValue(shown, meta.unit);
  const range = meta.min !== undefined && meta.max !== undefined ? tr("de {0} à {1}", meta.min, meta.max) : meta.min !== undefined ? tr("au moins {0}", meta.min) : meta.max !== undefined ? tr("au plus {0}", meta.max) : "";
  return (
    <div className="cfg-num">
      <div className="cfg-num-row">
        <input
          className="input"
          inputMode={meta.kind === "float" ? "decimal" : "numeric"}
          aria-label={label}
          aria-invalid={!!bad}
          placeholder={meta.ph ? txt(meta.ph) : undefined}
          value={text}
          onChange={(e) => {
            setText(e.target.value);
            setBad("");
          }}
          onBlur={commit}
          onKeyDown={(e) => e.key === "Enter" && commit()}
        />
        {meta.unit && <span className="muted small cfg-unit">{unitLabel(meta.unit)}</span>}
      </div>
      {bad ? <span className="cfg-bad small">{bad}</span> : (hint || range) && <span className="muted small">{[hint && `= ${hint}`, range].filter(Boolean).join(" · ")}</span>}
    </div>
  );
}

function EnumField({ meta, value, onSave, label }: FieldProps) {
  const opts = meta.options ?? [];
  const cur = typeof value === "string" ? value : "";
  const known = opts.some(([v]) => v === cur);
  return (
    <select className="input" aria-label={label} value={cur} onChange={(e) => e.target.value !== cur && onSave(e.target.value)}>
      {!known && <option value={cur}>{cur || tr("(non défini)")}</option>}
      {opts.map(([v, t]) => (
        <option key={v} value={v}>
          {txt(t)}
        </option>
      ))}
    </select>
  );
}

function TextField({ meta, value, def, onSave, onReset, label }: FieldProps) {
  const cur = typeof value === "string" ? value : "";
  const [text, setText] = useState(cur);
  const commit = () => {
    const t = text.trim();
    if (t === cur) return;
    // Vidé alors que le défaut est « rien » : on retire la clé plutôt que d'écrire une chaîne vide.
    if (t === "" && (def === null || def === undefined)) return onReset();
    onSave(t);
  };
  return <input className="input cfg-text" aria-label={label} placeholder={meta.ph ? txt(meta.ph) : undefined} value={text} onChange={(e) => setText(e.target.value)} onBlur={commit} onKeyDown={(e) => e.key === "Enter" && commit()} />;
}

function ListField({ meta, value, onSave, label }: FieldProps) {
  const items = Array.isArray(value) ? (value as string[]) : [];
  const [draft, setDraft] = useState("");
  const add = (raw: string) => {
    const parts = raw.split(",").map((s) => s.trim()).filter(Boolean);
    setDraft("");
    const next = [...items];
    for (const p of parts) if (!next.includes(p)) next.push(p);
    if (next.length !== items.length) onSave(next);
  };
  return (
    <div className="cfg-list">
      {items.map((it) => (
        <span className="cfg-tag" key={it}>
          <code>{it}</code>
          <button type="button" className="cfg-tag-x" aria-label={tr("Retirer {0}", it)} onClick={() => onSave(items.filter((x) => x !== it))}>
            <Icon name="close" size={12} />
          </button>
        </span>
      ))}
      <input
        className="cfg-tag-input"
        aria-label={label}
        placeholder={items.length ? tr("ajouter…") : meta.ph ? txt(meta.ph) : tr("ajouter…")}
        value={draft}
        onChange={(e) => (e.target.value.endsWith(",") ? add(e.target.value) : setDraft(e.target.value))}
        onKeyDown={(e) => {
          if (e.key === "Enter" && draft.trim()) {
            e.preventDefault();
            add(draft);
          } else if (e.key === "Backspace" && !draft && items.length) {
            // Pas d'effacement direct (il serait enregistré aussitôt, y compris le dernier utilisateur autorisé) : on va au bouton « Retirer ».
            e.preventDefault();
            [...(e.currentTarget.parentElement?.querySelectorAll<HTMLElement>(".cfg-tag-x") ?? [])].pop()?.focus();
          }
        }}
        onBlur={() => draft.trim() && add(draft)}
      />
    </div>
  );
}

function MultiField({ meta, value, onSave, label }: FieldProps) {
  const on = Array.isArray(value) ? (value as string[]) : [];
  const opts = meta.options ?? [];
  const toggle = (v: string) => {
    const next = on.includes(v) ? on.filter((x) => x !== v) : opts.map(([o]) => o).filter((o) => o === v || on.includes(o));
    onSave(next);
  };
  const extra = on.filter((v) => !opts.some(([o]) => o === v));
  return (
    <div className="cfg-multi" role="group" aria-label={label}>
      {opts.map(([v, t]) => (
        <button type="button" key={v} className={`chip${on.includes(v) ? " on" : ""}`} aria-pressed={on.includes(v)} onClick={() => toggle(v)}>
          {on.includes(v) && <Icon name="check" size={12} />} {txt(t)}
        </button>
      ))}
      {extra.map((v) => (
        <button type="button" key={v} className="chip on" aria-pressed onClick={() => onSave(on.filter((x) => x !== v))}>
          <Icon name="check" size={12} /> {v}
        </button>
      ))}
    </div>
  );
}

function JsonField({ value, onSave, label }: FieldProps) {
  const pretty = JSON.stringify(value ?? null, null, 2);
  const [text, setText] = useState(pretty);
  const [bad, setBad] = useState("");
  const commit = () => {
    try {
      const p = JSON.parse(text) as unknown;
      setBad("");
      if (!same(p, value)) onSave(p);
    } catch (e) {
      setBad(tr("JSON invalide : {0}", e instanceof Error ? e.message : String(e)));
    }
  };
  return (
    <div className="cfg-json">
      <textarea className="input mono" aria-label={label} aria-invalid={!!bad} rows={Math.min(10, Math.max(2, pretty.split("\n").length))} spellCheck={false} value={text} onChange={(e) => setText(e.target.value)} onBlur={commit} />
      {bad && <span className="cfg-bad small">{bad}</span>}
    </div>
  );
}

/** Le champ qui convient au type du réglage. */
export function Field(p: FieldProps) {
  switch (p.meta.kind) {
    case "bool":
      return <Switch on={p.value === true} label={p.label} onChange={p.onSave} />;
    case "int":
    case "float":
      return <NumberField {...p} />;
    case "enum":
      return <EnumField {...p} />;
    case "list":
      return <ListField {...p} />;
    case "multi":
      return <MultiField {...p} />;
    case "json":
      return <JsonField {...p} />;
    default:
      return <TextField {...p} />;
  }
}
