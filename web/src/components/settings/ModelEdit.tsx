"use client";

import { typedNumber as num } from "@/lib/numbers";
import { colon, tr } from "@/lib/i18n";
import { useState } from "react";
import { Err, Switch } from "./common";
import { updateModel, type ModelDetail } from "@/lib/settings";
import { errorText } from "@/lib/rpc";
import { Info } from "../Info";

const text = (n: number | null | undefined) => (n != null ? String(n) : "");

/**
 * Modifier un modèle déclaré : son nom affiché (l'alias reste la clé que les routages, profils et sessions
 * nomment, il ne change pas), sa fenêtre de contexte, ses prix et ses capacités. Le provider et l'identifiant
 * ne se changent pas : on déclare un autre modèle.
 */
export function ModelEdit({ d, onDone, onCancel }: { d: ModelDetail; onDone: (name: string) => void; onCancel: () => void }) {
  const [label, setLabel] = useState(d.label ?? "");
  const [context, setContext] = useState(text(d.context_window));
  const [maxOut, setMaxOut] = useState(text(d.max_output_tokens));
  const [priceIn, setPriceIn] = useState(text(d.price_input));
  const [priceOut, setPriceOut] = useState(text(d.price_output));
  const [vision, setVision] = useState(d.supports_vision);
  const [tools, setTools] = useState(d.supports_tools);
  const [reasoning, setReasoning] = useState(d.supports_reasoning);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");

  const submit = () => {
    // Une faute de frappe se signale : envoyée telle quelle, elle effacerait la valeur sans rien dire.
    const wrong = ([[tr("Fenêtre de contexte (jetons)"), context], [tr("Sortie maximale (jetons)"), maxOut], [tr("Prix d'entrée ($ / million)"), priceIn], [tr("Prix de sortie ($ / million)"), priceOut]] as const).find(([, v]) => Number.isNaN(num(v)));
    if (wrong) return setErr(tr("{0} : « {1} » n'est pas un nombre.", wrong[0], wrong[1]));
    setBusy(true);
    setErr("");
    updateModel({
      alias: d.alias,
      label: label.trim() || null,
      context_window: num(context),
      max_output_tokens: num(maxOut),
      price_input: num(priceIn),
      price_output: num(priceOut),
      supports_vision: vision,
      supports_tools: tools,
      supports_reasoning: reasoning,
      reasoning_levels: reasoning ? d.reasoning_levels ?? null : null,
      input_modalities: d.input_modalities ?? null,
    })
      .then(() => onDone(label.trim() || d.alias))
      .catch((e) => setErr(errorText(e)))
      .finally(() => setBusy(false));
  };

  return (
    <form
      className="mdl-detail"
      aria-label={tr("Modifier {0}", d.alias)}
      onSubmit={(e) => {
        e.preventDefault();
        submit();
      }}
    >
      <p className="muted small">
        {tr("Alias dans la configuration")}{colon()}<code>{d.alias}</code> · <code>{d.id}</code> <Info about={tr("Alias dans la configuration")}>{tr("L'alias ne change pas (routages, profils et sessions le nomment) ; seul le nom affiché se change.")}</Info>
      </p>
      <Err text={err} />
      <div className="mdl-grid">
        <label>
          {tr("Nom affiché")}
          <input className="input" value={label} maxLength={80} placeholder={d.alias} onChange={(e) => setLabel(e.target.value)} />
        </label>
        <label>
          {tr("Fenêtre de contexte (jetons)")}
          <input className="input" inputMode="numeric" value={context} onChange={(e) => setContext(e.target.value)} />
        </label>
        <label>
          {tr("Sortie maximale (jetons)")}
          <input className="input" inputMode="numeric" value={maxOut} onChange={(e) => setMaxOut(e.target.value)} />
          <span className="muted small">{tr("Avec l'API d'Anthropic, c'est la longueur maximale d'une réponse (16 384 sinon).")}</span>
        </label>
        <label>
          {tr("Prix d'entrée ($ / million)")}
          <input className="input" inputMode="decimal" value={priceIn} onChange={(e) => setPriceIn(e.target.value)} />
        </label>
        <label>
          {tr("Prix de sortie ($ / million)")}
          <input className="input" inputMode="decimal" value={priceOut} onChange={(e) => setPriceOut(e.target.value)} />
        </label>
      </div>
      <div className="mdl-switches">
        {(
          [
            [vision, setVision, tr("Vision (images en entrée)")],
            [tools, setTools, tr("Appel d'outils")],
            [reasoning, setReasoning, tr("Raisonnement")],
          ] as const
        ).map(([on, set, name]) => (
          <div key={name} className="mdl-switch">
            <Switch on={on} label={name} onChange={set} />
            <span>{name}</span>
          </div>
        ))}
      </div>
      <div className="card-actions">
        <button type="submit" className="btn primary" disabled={busy}>
          {busy ? tr("Enregistrement…") : tr("Enregistrer")}
        </button>
        <button type="button" className="btn" onClick={onCancel}>
          {tr("Annuler")}
        </button>
      </div>
    </form>
  );
}
