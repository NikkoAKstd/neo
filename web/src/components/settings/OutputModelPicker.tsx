"use client";

import { providerName } from "@/lib/models";
import { useEffect, useMemo, useState } from "react";
import { tr } from "@/lib/i18n";
import { declareModel, outputCatalog, type OutputModel, type ProviderOpt, type SpecialOutput } from "@/lib/settings";
import { Info } from "../Info";

/** Les providers qui peuvent publier une liste de modèles : une adresse et de quoi s'authentifier (un harnais externe n'a ni l'une ni l'autre). */
export const listedProviders = (providers: ProviderOpt[]) => providers.filter((p) => p.api_url && p.authenticated);

type Group = { provider: string; name: string; models: OutputModel[] };

// Une même liste sert plusieurs sélecteurs de l'écran (images, voix, décisions) : on ne la lit qu'une fois.
const cache = new Map<string, Promise<OutputModel[]>>();
const listOf = (provider: string, output: SpecialOutput) => {
  const key = `${provider}\u0000${output}`;
  let p = cache.get(key);
  if (!p) {
    p = outputCatalog(provider, output).then((c) => c.models).catch(() => []);
    cache.set(key, p);
  }
  return p;
};
const forget = (provider: string, output: SpecialOutput) => cache.delete(`${provider}\u0000${output}`);

const price = (m: OutputModel) => (m.price_input != null ? ` · ${m.price_input} $/M` : "");
const SEARCH_FROM = 12;

/**
 * Choisir, chez un provider déclaré, un modèle qui ne produit pas de texte (décisions, images, transcription,
 * voix). Chaque provider qui publie une liste est interrogé ; un provider sans modèle de ce type n'apparaît pas.
 * Un modèle déjà déclaré rend son alias ; sinon il est déclaré (identifiant exact) puis son alias est rendu.
 * Rien ne s'affiche quand aucun provider n'en propose.
 */
export function OutputModelPicker({ providers, output, label, ariaLabel, hint, current, onChosen }: {
  providers: ProviderOpt[];
  output: SpecialOutput;
  /** Titre au-dessus de la liste ; sans lui, la liste se présente seule. */
  label?: string;
  /** Nom accessible quand plusieurs listes sont à l'écran et qu'aucun titre ne s'affiche. */
  ariaLabel?: string;
  hint?: string;
  /** L'alias réglé : sa ligne est celle qui est sélectionnée. */
  current: string;
  /** Appelé avec l'alias retenu (déclaré à l'instant, au besoin). */
  onChosen: (alias: string) => void;
}) {
  const [groups, setGroups] = useState<Group[]>([]);
  const [q, setQ] = useState("");
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");
  const cands = useMemo(() => listedProviders(providers), [providers]);
  const load = () =>
    Promise.all(cands.map(async (p) => ({ provider: p.slug, name: providerName(p, providers), models: await listOf(p.slug, output) }))).then((g) => setGroups(g.filter((x) => x.models.length > 0)));
  useEffect(() => {
    void load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [cands, output]);
  const total = groups.reduce((n, g) => n + g.models.length, 0);
  if (total === 0) return null;
  const key = (provider: string, id: string) => `${provider}\u0000${id}`;
  const chosen = groups.flatMap((g) => g.models.filter((m) => m.alias && m.alias === current).map((m) => key(g.provider, m.id)))[0] ?? "";
  const needle = q.trim().toLowerCase();
  const keep = (m: OutputModel) => !needle || m.id.toLowerCase().includes(needle) || (m.name ?? "").toLowerCase().includes(needle);
  const choose = async (k: string) => {
    const [provider, id] = k.split("\u0000");
    const m = groups.find((g) => g.provider === provider)?.models.find((x) => x.id === id);
    if (!provider || !m) return;
    setErr("");
    if (m.alias) return onChosen(m.alias);
    setBusy(true);
    try {
      const r = await declareModel({ provider, model: m.id, price_input: m.price_input, price_output: m.price_output });
      onChosen(r.alias);
      forget(provider, output);
      await load();
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };
  const option = (g: Group, m: OutputModel) => (
    <option key={key(g.provider, m.id)} value={key(g.provider, m.id)}>
      {m.id}
      {price(m)}
      {m.alias ? " ✓" : ""}
    </option>
  );
  const many = groups.length > 1;
  return (
    <div className="cfg-auto-f mdl-pick">
      {label && <span>{label}</span>}
      {total >= SEARCH_FROM && <input className="input" type="search" value={q} placeholder={tr("Filtrer la liste…")} aria-label={tr("Filtrer la liste…")} onChange={(e) => setQ(e.target.value)} spellCheck={false} />}
      <span className="mdl-pick-line">
      <select className="input" aria-label={label ?? ariaLabel ?? tr("Choisir dans le catalogue…")} value={chosen} disabled={busy} onChange={(e) => void choose(e.target.value)}>
        <option value="">{tr("Choisir dans le catalogue…")}</option>
        {groups.map((g) => {
          const ms = g.models.filter(keep);
          return many ? (
            <optgroup key={g.provider} label={g.name}>
              {ms.map((m) => option(g, m))}
            </optgroup>
          ) : (
            ms.map((m) => option(g, m))
          );
        })}
      </select>
      {hint && <Info about={ariaLabel}>{hint}</Info>}
      </span>
      {err && <span className="banner error" role="alert">{err}</span>}
    </div>
  );
}
