"use client";

import { typedNumber as num } from "@/lib/numbers";
import { intlLocale, tr } from "@/lib/i18n";
import { useMemo, useRef, useState } from "react";
import { Err, Switch } from "./common";
import { Icon } from "../Icon";
import {
  EFFORT_STEPS,
  NO_FILTER,
  USAGE_LABELS,
  contextShare,
  effortLabel,
  filterCatalog,
  formatCost,
  formatPrice,
  formatTokens,
  turnCost,
  TYPICAL_TURN,
  usageCounts,
  type CatalogFilter,
  providerName,
} from "@/lib/models";
import { declareModel, modelCatalog, type Catalog, type CatalogModel, type ProviderOpt } from "@/lib/settings";
import { errorText } from "@/lib/rpc";
import { Info } from "../Info";

const PAGE = 60;

/** Jauge de fenêtre de contexte : échelle logarithmique de 4 k à 2 M, la valeur écrite à côté. */
export function ContextMeter({ tokens }: { tokens?: number | null }) {
  return (
    <span className="ctx-meter" title={tokens ? tr("{0} jetons de contexte", tokens.toLocaleString(intlLocale())) : tr("Fenêtre de contexte inconnue")}>
      <span className="ctx-track">
        <span className="ctx-fill" style={{ transform: `scaleX(${contextShare(tokens)})` }} />
      </span>
      <span className="ctx-val">{formatTokens(tokens)}</span>
    </span>
  );
}

/** Ce que le modèle sait faire : une pastille par capacité connue ; une capacité inconnue n'est pas affichée. */
export function CapChips({ vision, tools, reasoning, fast }: { vision?: boolean | null; tools?: boolean | null; reasoning?: boolean | null; fast?: boolean }) {
  return (
    <span className="caps">
      {vision && <span className="cap">{tr("Vision")}</span>}
      {tools && <span className="cap">{tr("Outils")}</span>}
      {reasoning && <span className="cap">{tr("Raisonnement")}</span>}
      {fast && <span className="cap">{tr("Rapide")}</span>}
    </span>
  );
}

/** Prix d'entrée et de sortie, et ce que coûte un tour type : de quoi comparer deux modèles d'un coup d'œil. */
export function PriceLine({ input, output }: { input?: number | null; output?: number | null }) {
  const cost = turnCost(input, output);
  return (
    <span className="price" title={tr("Par million de jetons. Tour type : {0} en entrée, {1} en sortie.", formatTokens(TYPICAL_TURN.input), formatTokens(TYPICAL_TURN.output))}>
      <span>
        <span className="muted">{tr("entrée")}</span> {formatPrice(input)}
      </span>
      <span>
        <span className="muted">{tr("sortie")}</span> {formatPrice(output)}
      </span>
      {cost != null && <b>≈ {formatCost(cost)}{" "}{tr("/ tour")}</b>}
    </span>
  );
}

type Form = {
  alias: string;
  context: string;
  maxOut: string;
  priceIn: string;
  priceOut: string;
  vision: boolean;
  tools: boolean;
  reasoning: boolean;
  levels: string[];
};


/** Un modèle saisi à la main : rien n'est connu, sauf qu'un harnais garde sa propre boucle d'outils. */
function manualModel(id: string, kind: string): CatalogModel {
  return {
    id,
    usage: "chat",
    context_source: "unknown",
    input_modalities: [],
    output_modalities: [],
    supports_tools: kind.startsWith("engine-") ? false : null,
    declared: false,
  };
}

function startForm(m: CatalogModel): Form {
  return {
    alias: "",
    context: m.context_window ? String(m.context_window) : "",
    maxOut: m.max_output_tokens ? String(m.max_output_tokens) : "",
    priceIn: m.price_input != null ? String(m.price_input) : "",
    priceOut: m.price_output != null ? String(m.price_output) : "",
    vision: !!m.supports_vision,
    tools: m.supports_tools ?? true,
    reasoning: !!m.supports_reasoning,
    levels: [],
  };
}

function Detail({ provider, format, model, onDone, onCancel }: { provider: string; format: string; model: CatalogModel; onDone: (alias: string) => void; onCancel: () => void }) {
  const [f, setF] = useState<Form>(() => startForm(model));
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");
  const set = <K extends keyof Form>(k: K, v: Form[K]) => setF((x) => ({ ...x, [k]: v }));
  const cost = turnCost(num(f.priceIn), num(f.priceOut));
  const ctx = num(f.context) || null;

  const submit = () => {
    // Une faute de frappe se signale : envoyée telle quelle, elle effacerait la valeur sans rien dire.
    const wrong = ([[tr("Fenêtre de contexte (jetons)"), f.context], [tr("Sortie maximale (jetons)"), f.maxOut], [tr("Prix d'entrée ($ / million)"), f.priceIn], [tr("Prix de sortie ($ / million)"), f.priceOut]] as const).find(([, v]) => Number.isNaN(num(v)));
    if (wrong) return setErr(tr("{0} : « {1} » n'est pas un nombre.", wrong[0], wrong[1]));
    setBusy(true);
    setErr("");
    const modalities = model.input_modalities.filter((m) => ["text", "image", "audio", "video", "file"].includes(m));
    declareModel({
      provider,
      model: model.id,
      alias: f.alias.trim() || undefined,
      context_window: ctx,
      max_output_tokens: num(f.maxOut),
      price_input: num(f.priceIn),
      price_cache_read: model.price_cache_read,
      price_output: num(f.priceOut),
      supports_vision: f.vision,
      supports_tools: f.tools,
      supports_reasoning: f.reasoning,
      reasoning_levels: f.reasoning && f.levels.length ? f.levels : null,
      input_modalities: modalities.length ? modalities : null,
    })
      .then((r) => onDone(r.alias))
      .catch((e) => setErr(errorText(e)))
      .finally(() => setBusy(false));
  };

  return (
    <form
      className="mdl-detail"
      onSubmit={(e) => {
        e.preventDefault();
        submit();
      }}
    >
      <div className="mdl-detail-head">
        <div>
          <h4 aria-level={3}>{model.name ?? model.id}</h4>
          <code className="muted small">{model.id}</code>
        </div>
        <button type="button" className="icon-btn" aria-label={tr("Fermer le détail")} onClick={onCancel}>
          <Icon name="close" size={16} />
        </button>
      </div>
      <Err text={err} />
      {(model.usage === "embedding" || model.usage === "video" || model.usage === "rerank") && (
        <p className="muted small">{tr("Déclaré seulement : aucun réglage ne l'utilise encore.")}</p>
      )}
      <div className="mdl-summary" aria-live="polite">
        <div>
          <span className="form-label">{tr("Contexte")}</span>
          <ContextMeter tokens={ctx} />
        </div>
        <div>
          <span className="form-label">{tr("Tour type")}</span>
          <b className="mdl-cost">{formatCost(cost)}</b>
          <span className="muted small"> ({formatTokens(TYPICAL_TURN.input)}{" "}{tr("en entrée,")}{" "}{formatTokens(TYPICAL_TURN.output)}{" "}{tr("en sortie)")}</span>
        </div>
      </div>
      <div className="mdl-grid">
        <label>
          {tr("Alias dans la configuration")}
          <input className="input" value={f.alias} placeholder={tr("généré depuis l'identifiant")} maxLength={64} onChange={(e) => set("alias", e.target.value.toLowerCase())} />
        </label>
        <label>
          {tr("Fenêtre de contexte (jetons)")}
          <input className="input" inputMode="numeric" value={f.context} placeholder={model.context_source === "unknown" ? tr("inconnue") : ""} onChange={(e) => set("context", e.target.value)} />
        </label>
        <label>
          {tr("Sortie maximale (jetons)")}
          <input className="input" inputMode="numeric" value={f.maxOut} onChange={(e) => set("maxOut", e.target.value)} />
        </label>
        <label>
          {tr("Prix d'entrée ($ / million)")}
          <input className="input" inputMode="decimal" value={f.priceIn} onChange={(e) => set("priceIn", e.target.value)} />
        </label>
        <label>
          {tr("Prix de sortie ($ / million)")}
          <input className="input" inputMode="decimal" value={f.priceOut} onChange={(e) => set("priceOut", e.target.value)} />
        </label>
      </div>
      <div className="mdl-switches">
        {(
          [
            ["vision", tr("Vision (images en entrée)")],
            ["tools", tr("Appel d'outils")],
            ["reasoning", tr("Raisonnement")],
          ] as const
        ).map(([k, label]) => (
          <div key={k} className="mdl-switch">
            <Switch on={f[k]} label={label} onChange={(v) => set(k, v)} />
            <span>{label}</span>
          </div>
        ))}
      </div>
      {f.reasoning && (
        <fieldset className="mdl-levels">
          <legend className="form-label">{tr("Niveaux d'effort (vide : ceux que le modèle annonce)")}</legend>
          <div className="chips">
            {EFFORT_STEPS.map((s) => {
              const on = f.levels.includes(s);
              return (
                <button
                  key={s}
                  type="button"
                  className={`chip level${on ? " on" : ""}`}
                  aria-pressed={on}
                  onClick={() => set("levels", on ? f.levels.filter((x) => x !== s) : [...f.levels, s])}
                >
                  {effortLabel(s)}
                </button>
              );
            })}
          </div>
        </fieldset>
      )}
      <p className="muted small">
        {tr("Redémarrage requis ensuite.")}{" "}<Info about={tr("Redémarrage requis ensuite.")}>{format === "harness" ? tr("Harnais externe (provider") : tr("Format d'API : chat/completions (provider")}{" "}<code>{provider}</code>{tr("). Les valeurs ci-dessus sont écrites dans")}{" "}<code>config.yaml</code>{" "}{tr("; le serveur doit être redémarré pour proposer le modèle (un bouton le fait ensuite).")}</Info>
      </p>
      <div className="card-actions">
        <button type="submit" className="btn primary" disabled={busy}>
          {busy ? <span className="spinner" aria-hidden="true" /> : <Icon name="plus" size={15} />}
          {tr("Ajouter à la configuration")}
        </button>
        <button type="button" className="btn ghost" onClick={onCancel}>
          {tr("Annuler")}
        </button>
      </div>
    </form>
  );
}

/** Ajouter un modèle : on lit la liste du provider, on filtre, on compare, on déclare. */
export function ModelCatalog({ providers, onAdded }: { providers: ProviderOpt[]; onAdded: (alias: string) => void }) {
  const [slug, setSlug] = useState("");
  const [cat, setCat] = useState<Catalog | null>(null);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");
  const [f, setF] = useState<CatalogFilter>(NO_FILTER);
  const [shown, setShown] = useState(PAGE);
  const [pick, setPick] = useState<CatalogModel | null>(null);
  const [added, setAdded] = useState<string[]>([]);
  const [manualId, setManualId] = useState("");
  const seq = useRef(0);

  const load = (s: string) => {
    setSlug(s);
    setCat(null);
    setPick(null);
    setErr("");
    if (s !== slug) setAdded([]);
    // Un catalogue lent peut arriver après le choix d'un autre provider : seul le dernier demandé s'affiche.
    const mine = ++seq.current;
    if (!s) return setBusy(false);
    setBusy(true);
    modelCatalog(s)
      .then((c) => {
        if (mine !== seq.current) return;
        setCat(c);
        setShown(PAGE);
      })
      .catch((e) => mine === seq.current && setErr(errorText(e)))
      .finally(() => mine === seq.current && setBusy(false));
  };

  const rows = useMemo(() => (cat ? filterCatalog(cat.models.map((m) => (added.includes(m.id) ? { ...m, declared: true } : m)), f) : []), [cat, f, added]);
  const usages = useMemo(() => (cat ? usageCounts(cat.models) : []), [cat]);
  const patch = (p: Partial<CatalogFilter>) => {
    setF((x) => ({ ...x, ...p }));
    setShown(PAGE);
  };

  return (
    <div className="stack-sm">
      <div className="mdl-source">
        <label className="mdl-provider">
          <span className="form-label">{tr("Provider")}</span>
          <select className="input" value={slug} onChange={(e) => load(e.target.value)}>
            <option value="">{tr("Choisir un provider…")}</option>
            {providers.map((p) => (
              <option key={p.slug} value={p.slug}>
                {providerName(p, providers)}
                {p.authenticated ? "" : tr(" (clé absente)")}
              </option>
            ))}
          </select>
        </label>
        {slug && (
          <button type="button" className="btn" disabled={busy} onClick={() => load(slug)}>
            <Icon name="refresh" size={15} className={busy ? "spin" : ""} />
            {tr("Recharger la liste")}
          </button>
        )}
      </div>
      <Err text={err} />
      {busy && (
        <ul className="rows" aria-label={tr("Chargement du catalogue")} aria-busy="true">
          {[0, 1, 2, 3].map((i) => (
            <li key={i} className="mdl-skel">
              <span className="skeleton" style={{ width: `${46 + i * 9}%` }} />
            </li>
          ))}
        </ul>
      )}
      {cat?.manual && (
        <div className="stack-sm">
          <p className="muted small">
            {tr("Pas de liste publiée : saisissez l'identifiant (par exemple")}{" "}<code>sonnet</code>{tr(")")}.
          </p>
          <form
            className="mdl-source"
            onSubmit={(e) => {
              e.preventDefault();
              const id = manualId.trim();
              if (id) setPick(manualModel(id, cat.kind));
            }}
          >
            <label className="mdl-provider">
              <span className="form-label">{tr("Identifiant du modèle")}</span>
              <input className="input" value={manualId} maxLength={200} placeholder="sonnet" onChange={(e) => setManualId(e.target.value)} />
            </label>
            <button type="submit" className="btn" disabled={!manualId.trim()}>
              <Icon name="plus" size={15} />
              {tr("Continuer")}
            </button>
          </form>
          {cat.models.length > 0 && (
            <div className="chips" role="group" aria-label={tr("Suggestions")}>
              {cat.models.map((m) => (
                <button key={m.id} type="button" className="chip" disabled={m.declared || added.includes(m.id)} title={m.name ?? undefined} onClick={() => { setManualId(m.id); setPick(m); }}>
                  {m.id}
                  {(m.declared || added.includes(m.id)) && <>{" "}<Icon name="check" size={11} /></>}
                </button>
              ))}
            </div>
          )}
          {pick && (
            <Detail
              key={pick.id}
              provider={cat.provider}
              format={cat.format}
              model={pick}
              onCancel={() => setPick(null)}
              onDone={(alias) => {
                setAdded((a) => [...a, pick.id]);
                setPick(null);
                setManualId("");
                onAdded(alias);
              }}
            />
          )}
        </div>
      )}
      {cat && !cat.manual && (
        <>
          <div className="mdl-filters">
            <label className="search">
              <Icon name="search" size={15} />
              <input aria-label={tr("Rechercher dans le catalogue")} placeholder={tr("Rechercher parmi {0} modèles…", cat.total.toLocaleString(intlLocale()))} value={f.q} onChange={(e) => patch({ q: e.target.value })} />
            </label>
            <label className="mdl-sort">
              <span className="sr-only">{tr("Trier par")}</span>
              <select className="input" value={f.sort} onChange={(e) => patch({ sort: e.target.value as CatalogFilter["sort"] })}>
                <option value="name">{tr("Trier : nom")}</option>
                <option value="price">{tr("Trier : moins cher")}</option>
                <option value="context">{tr("Trier : plus grand contexte")}</option>
              </select>
            </label>
          </div>
          <div className="chips mdl-chips" role="group" aria-label={tr("Filtres")}>
            <button type="button" className={`chip${f.usage === "all" ? " on" : ""}`} aria-pressed={f.usage === "all"} onClick={() => patch({ usage: "all" })}>
              {tr("Tous")}
            </button>
            {usages.map(([u, n]) => (
              <button key={u} type="button" className={`chip${f.usage === u ? " on" : ""}`} aria-pressed={f.usage === u} onClick={() => patch({ usage: f.usage === u ? "all" : u })}>
                {USAGE_LABELS[u]} <span className="muted">{n}</span>
              </button>
            ))}
            <span className="mdl-sep" aria-hidden="true" />
            {(
              [
                ["vision", "Vision"],
                ["tools", tr("Outils")],
                ["reasoning", tr("Raisonnement")],
                ["hideDeclared", tr("Masquer les ajoutés")],
              ] as const
            ).map(([k, label]) => (
              <button key={k} type="button" className={`chip${f[k] ? " on" : ""}`} aria-pressed={f[k]} onClick={() => patch({ [k]: !f[k] })}>
                {label}
              </button>
            ))}
          </div>
          {cat.truncated && <p className="muted small">{tr("Liste tronquée aux")}{" "}{cat.models.length.toLocaleString(intlLocale())}{" "}{tr("premiers modèles : affinez la recherche.")}</p>}
          <p className="muted small" role="status">
            {rows.length.toLocaleString(intlLocale())}{" "}{tr("modèle")}{rows.length > 1 ? "s" : ""}
            {cat.models.every((m) => m.price_input == null) && tr(" · prix non publiés par ce provider")}
          </p>
          <div className={`mdl-split${pick ? " open" : ""}`}>
            <ul className="rows mdl-list">
              {rows.length === 0 && <li className="list-empty muted center">{tr("Aucun modèle ne correspond.")}</li>}
              {rows.slice(0, shown).map((m) => (
                <li key={m.id} className={`mdl-row${pick?.id === m.id ? " current" : ""}`}>
                  <button type="button" className="row-main" aria-pressed={pick?.id === m.id} disabled={m.declared} onClick={() => setPick(m)}>
                    <span className="mdl-id">
                      <code>{m.id}</code>
                      {m.declared && (
                        <span className="badge">
                          <Icon name="check" size={11} />{" "}{tr("ajouté")}
                        </span>
                      )}
                      <span className="badge">{USAGE_LABELS[m.usage]}</span>
                    </span>
                    <span className="mdl-facts">
                      <ContextMeter tokens={m.context_window} />
                      <PriceLine input={m.price_input} output={m.price_output} />
                      <CapChips vision={m.supports_vision} tools={m.supports_tools} reasoning={m.supports_reasoning} />
                    </span>
                  </button>
                </li>
              ))}
              {rows.length > shown && (
                <li className="mdl-more">
                  <button type="button" className="btn ghost" onClick={() => setShown((n) => n + PAGE)}>
                    {tr("Afficher")}{" "}{Math.min(PAGE, rows.length - shown)}{" "}{tr("de plus")}
                  </button>
                </li>
              )}
            </ul>
            {pick && (
              <Detail
                key={pick.id}
                provider={cat.provider}
                format={cat.format}
                model={pick}
                onCancel={() => setPick(null)}
                onDone={(alias) => {
                  setAdded((a) => [...a, pick.id]);
                  setPick(null);
                  onAdded(alias);
                }}
              />
            )}
          </div>
        </>
      )}
    </div>
  );
}

