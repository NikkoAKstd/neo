"use client";

import { useEffect, useState, type ReactNode } from "react";
import { tr } from "@/lib/i18n";
import { modelOptions, type ProviderOpt } from "@/lib/settings";
import { routingChoices } from "@/lib/modelChoices";
import { OutputModelPicker } from "./OutputModelPicker";
import { Advanced } from "./Advanced";
import { Info } from "../Info";

export type AutoRouting = {
  router: string;
  alias: string;
  simple: string;
  intermediate: string;
  complex: string;
  fallback_tier: string;
  min_confidence: number;
  timeout_s: number;
  effort: string;
  simple_effort: string;
  intermediate_effort: string;
  complex_effort: string;
  max_effort: string;
  instructions: string;
  simple_hint: string;
  intermediate_hint: string;
  complex_hint: string;
  effort_instructions: string;
  effort_low_hint: string;
  effort_medium_hint: string;
  effort_high_hint: string;
};

/** La grille intégrée au serveur (`auto_router.rs`, vérifiée par un test) : le formulaire la montre en clair. */
export const BUILTIN_GRID = {
  instructions: "Classify how demanding the user's request is for an AI assistant that can use tools (files, shell, web). Pick the lowest tier that will do the job well.",
  simple_hint: "A short, self-contained request: a greeting, a quick factual question, a rewording, a translation, a trivial lookup or a one-step command. No multi-step reasoning.",
  intermediate_hint: "An ordinary task: explaining a concept, summarizing or drafting a document, a small edit or script, answering with some reasoning or a few tool calls.",
  complex_hint: "A demanding task: debugging or designing across several files, architecture or algorithmic work, careful multi-step planning, long research, math or logic that needs deep reasoning, or anything where a mistake is costly.",
  effort_instructions: "Decide how much step-by-step reasoning the assistant should spend before answering this request. Pick the lowest level that will do the job well.",
  effort_low_hint: "Little or no deliberation needed: a direct answer, a lookup, a rewording or a mechanical edit, even if it is long.",
  effort_medium_hint: "Some reasoning needed: weighing a few options, a short derivation, planning a handful of steps.",
  effort_high_hint: "Deep reasoning needed: subtle bugs, concurrency, algorithms, math or logic puzzles, trade-offs with many interacting constraints, or anything where a wrong turn is costly.",
} as const;
type GridKey = keyof typeof BUILTIN_GRID;
const GRID_KEYS = Object.keys(BUILTIN_GRID) as GridKey[];

/** Les valeurs par défaut du serveur (`AutoRouting::default`). */
export const AUTO_DEFAULTS: AutoRouting = {
  router: "",
  alias: "auto",
  simple: "",
  intermediate: "",
  complex: "",
  fallback_tier: "intermediate",
  min_confidence: 0,
  timeout_s: 8,
  effort: "off",
  simple_effort: "low",
  intermediate_effort: "medium",
  complex_effort: "high",
  max_effort: "high",
  instructions: "",
  simple_hint: "",
  intermediate_hint: "",
  complex_hint: "",
  effort_instructions: "",
  effort_low_hint: "",
  effort_medium_hint: "",
  effort_high_hint: "",
};

/** Les champs derrière « Avancé » : modifiés, ils ouvrent la zone d'eux-mêmes. */
const ADV_KEYS: (keyof AutoRouting)[] = ["timeout_s", "min_confidence", "max_effort", "alias", ...GRID_KEYS];

const EFFORTS: [string, string][] = [
  ["none", "Aucun"],
  ["minimal", "Minimal"],
  ["low", "Faible"],
  ["medium", "Moyen"],
  ["high", "Élevé"],
  ["xhigh", "Très élevé"],
  ["max", "Maximal"],
];
const TIERS: [string, string][] = [
  ["simple", "Simple"],
  ["intermediate", "Intermédiaire"],
  ["complex", "Complexe"],
];

/** Formulaire du routage automatique : les champs dans l'ordre où on les remplit, enregistrés d'un bloc. */
export function AutoRoutingForm({ value, pending, onSave, onReset }: { value: Partial<AutoRouting> | null; pending: boolean; onSave: (v: AutoRouting) => void; onReset: () => void }) {
  // La grille s'édite en clair : un champ vide côté serveur montre le texte intégré.
  const [f, setF] = useState<AutoRouting>(() => {
    const v = { ...AUTO_DEFAULTS, ...(value ?? {}) };
    for (const k of GRID_KEYS) if (!v[k].trim()) v[k] = BUILTIN_GRID[k];
    return v;
  });
  const [bad, setBad] = useState("");
  const [missing, setMissing] = useState<string[]>([]);
  const [providers, setProviders] = useState<ProviderOpt[]>([]);
  const load = () =>
    modelOptions()
      .then((o) => setProviders(o.providers))
      .catch(() => undefined);
  useEffect(() => {
    void load();
  }, []);
  const set = <K extends keyof AutoRouting>(k: K, v: AutoRouting[K]) => setF((x) => ({ ...x, [k]: v }));
  const save = () => {
    const empty = (["router", "simple", "intermediate", "complex"] as const).filter((k) => !f[k].trim());
    setMissing(empty);
    if (empty.length) return setBad(tr("À renseigner : {0}.", empty.map((k) => (k === "router" ? tr("le modèle de décision") : tr("le palier {0}", TIERS.find(([t]) => t === k)?.[1] ?? k))).join(", ")));
    setBad("");
    const out: AutoRouting = { ...f, router: f.router.trim(), simple: f.simple.trim(), intermediate: f.intermediate.trim(), complex: f.complex.trim() };
    // Un texte identique à l'intégré reste vide : il suivra les améliorations du serveur.
    for (const k of GRID_KEYS) if (out[k].trim() === BUILTIN_GRID[k]) out[k] = "";
    onSave(out);
  };
  const model = (k: "router" | "simple" | "intermediate" | "complex", label: string, hint?: string, extra?: ReactNode) => {
    const choices = routingChoices(providers, k === "router" ? "router" : "tier");
    const known = choices.some((c) => c.value === f[k]);
    const invalid = missing.includes(k) && !f[k].trim();
    return (
      <div className="cfg-auto-f">
        <span className="label-row"><label htmlFor={`auto-${k}`}>{label}</label>{hint && <Info about={label}>{hint}</Info>}</span>
          <select id={`auto-${k}`} className="input" value={f[k]} aria-invalid={invalid || undefined} onChange={(e) => { set(k, e.target.value); setMissing((m) => m.filter((x) => x !== k)); }}>
            <option value="">{tr("Choisir un modèle…")}</option>
            {f[k] && !known && <option value={f[k]}>{f[k]}</option>}
            {choices.map((c) => <option key={c.value} value={c.value}>{c.label}</option>)}
          </select>
        {invalid && <span className="field-error" role="alert">{tr("À renseigner")}</span>}
        {extra}
      </div>
    );
  };
  const routerPicker = () => (
    <OutputModelPicker
      providers={providers}
      output="decisions"
      ariaLabel={tr("Catalogue : modèle de décision")}
      hint={tr("Les modèles de décision n'apparaissent pas dans la liste de chat : le choix déclare l'identifiant exact et le sélectionne ci-dessus.")}
      current={f.router}
      onChosen={(alias) => {
        set("router", alias);
        setMissing((m) => m.filter((x) => x !== "router"));
        void load();
      }}
    />
  );
  const pick = (k: keyof AutoRouting, label: string, opts: [string, string][], hint?: string) => (
    <div className="cfg-auto-f">
      <span className="label-row"><label htmlFor={`auto-${k}`}>{label}</label>{hint && <Info about={label}>{hint}</Info>}</span>
      <select id={`auto-${k}`} className="input" value={String(f[k])} onChange={(e) => set(k, e.target.value as never)}>
        {opts.map(([v, t]) => (
          <option key={v} value={v}>{tr(t)}</option>
        ))}
      </select>
    </div>
  );
  const num = (k: "min_confidence" | "timeout_s", label: string, hint: string) => (
    <div className="cfg-auto-f">
      <span className="label-row"><label htmlFor={`auto-${k}`}>{label}</label><Info about={label}>{hint}</Info></span>
      <input id={`auto-${k}`} className="input" inputMode="decimal" value={String(f[k])} onChange={(e) => { const n = Number(e.target.value.replace(",", ".")); if (e.target.value !== "" && Number.isFinite(n)) set(k, n); }} />
    </div>
  );
  const grid = (k: GridKey, label: string) => (
    <label className="cfg-auto-f wide">
      <span>{label}</span>
      <textarea className="input" rows={3} value={f[k]} onChange={(e) => set(k, e.target.value)} spellCheck={false} />
    </label>
  );
  const tierEffort = f.effort === "tier";
  // Un réglage avancé déjà modifié : le bouton « Avancé » s'ouvre de lui-même, rien n'est caché.
  const advDirty = ADV_KEYS.some((k) => value != null && value[k] !== undefined && value[k] !== "" && value[k] !== AUTO_DEFAULTS[k]);
  return (
    <div className="cfg-auto">
      <h4 aria-level={3}>{tr("1. Le routeur")}</h4>
      <div className="cfg-auto-grid">
        {model("router", tr("Modèle de décision"), tr("Le modèle qui classe chaque message (par exemple typesafe/jev-1.14, chez OpenRouter)."), routerPicker())}
        {pick("fallback_tier", tr("Palier de repli"), TIERS, tr("Utilisé quand le routeur échoue, tarde ou doute."))}
      </div>
      <h4 aria-level={3}>{tr("2. Un modèle par palier")}</h4>
      <div className="cfg-auto-grid">
        {model("simple", tr("Simple"), tr("Salutations, questions courtes, reformulations."))}
        {model("intermediate", tr("Intermédiaire"), tr("Tâches ordinaires, petits scripts."))}
        {model("complex", tr("Complexe"), tr("Débogage multi-fichiers, architecture, raisonnement."))}
      </div>
      <h4 aria-level={3}>{tr("3. Effort de raisonnement")}</h4>
      <div className="cfg-auto-grid">
        {pick("effort", tr("Qui règle l'effort"), [["off", "Personne (celui de la conversation)"], ["tier", "Un effort par palier"], ["router", "Le routeur choisit"]])}
        {tierEffort && pick("simple_effort", tr("Effort — simple"), EFFORTS)}
        {tierEffort && pick("intermediate_effort", tr("Effort — intermédiaire"), EFFORTS)}
        {tierEffort && pick("complex_effort", tr("Effort — complexe"), EFFORTS)}
        {f.effort === "router" && <span className="muted small cfg-auto-note">{tr("Le routeur choisit à chaque message.")} <Info about={tr("Effort")}>{tr("Le routeur choisit faible, moyen ou élevé ; en cas d'échec ou de doute, l'effort du palier (réglé ci-dessous).")}</Info></span>}
        {f.effort === "router" && pick("simple_effort", tr("Effort de repli — simple"), EFFORTS)}
        {f.effort === "router" && pick("intermediate_effort", tr("Effort de repli — intermédiaire"), EFFORTS)}
        {f.effort === "router" && pick("complex_effort", tr("Effort de repli — complexe"), EFFORTS)}
      </div>
      <Advanced defaultOpen={advDirty}>
        <h4 aria-level={3}>{tr("Classification")}</h4>
        <div className="cfg-auto-grid">
          {num("timeout_s", tr("Délai d'une classification"), tr("secondes (1 à 60) ; au-delà, le palier de repli"))}
          {num("min_confidence", tr("Confiance minimale"), tr("de 0 à 1 ; en dessous, le palier de repli (0 : toujours le choix du routeur)"))}
          {f.effort !== "off" && pick("max_effort", tr("Plafond de l'effort"), EFFORTS, tr("Le raisonnement se facture comme de la sortie."))}
        </div>
        <h4 aria-level={3}>{tr("Grille d'évaluation")} <Info about={tr("Grille d'évaluation")}>{tr("Ce que le routeur lit pour classer un message. Modifiez les textes (en anglais, la langue du routeur) ; un texte identique à celui d'origine suit les améliorations du serveur.")}</Info></h4>
        <div className="cfg-auto-grid">
          {grid("instructions", tr("Consigne : complexité"))}
          {grid("simple_hint", tr("Palier simple"))}
          {grid("intermediate_hint", tr("Palier intermédiaire"))}
          {grid("complex_hint", tr("Palier complexe"))}
        </div>
        {f.effort === "router" && (
          <>
            <p className="muted small">{tr("Grille de l'effort (utilisée quand le routeur choisit l'effort).")}</p>
            <div className="cfg-auto-grid">
              {grid("effort_instructions", tr("Consigne : effort"))}
              {grid("effort_low_hint", tr("Effort faible"))}
              {grid("effort_medium_hint", tr("Effort moyen"))}
              {grid("effort_high_hint", tr("Effort élevé"))}
            </div>
          </>
        )}
        <div className="cfg-auto-actions">
          <button type="button" className="btn" onClick={() => setF((x) => ({ ...x, ...BUILTIN_GRID }))}>{tr("Rétablir la grille d'origine")}</button>
        </div>
        <h4 aria-level={3}>{tr("Nom du modèle virtuel")}</h4>
        <div className="cfg-auto-grid">
          <div className="cfg-auto-f">
            <span className="label-row"><label htmlFor="auto-alias">{tr("Nom du modèle virtuel")}</label><Info about={tr("Nom du modèle virtuel")}>{tr("Ce qu'on choisit comme modèle pour activer le routage (par défaut auto).")}</Info></span>
            <input id="auto-alias" className="input" value={f.alias} onChange={(e) => set("alias", e.target.value)} spellCheck={false} />
            </div>
        </div>
      </Advanced>
      {bad && <div className="banner error" role="alert">{bad}</div>}
      <div className="cfg-auto-actions">
        <button type="button" className="btn primary" onClick={save}>{tr("Enregistrer le routage")}</button>
        {value && <button type="button" className="btn" onClick={onReset}>{tr("Désactiver le routage")}</button>}
        {pending && <span className="muted small" role="status">{tr("Enregistré. Un redémarrage du serveur est nécessaire.")}</span>}
      </div>
    </div>
  );
}
