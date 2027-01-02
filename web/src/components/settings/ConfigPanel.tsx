"use client";

import { tr, trn } from "@/lib/i18n";
import { useEffect, useMemo, useState } from "react";
import { Err, useLoad } from "./common";
import { RestartButton } from "./RestartButton";
import { Field, isWide } from "./ConfigFields";
import { AutoRoutingForm } from "./AutoRoutingForm";
import { Icon } from "../Icon";
import { askConfirm } from "../Dialogs";
import { getRole, putServerConfig, serverConfig, unsetServerConfig, type ServerSetting } from "@/lib/settings";
import { errorText } from "@/lib/rpc";
import { humanValue, isChosenInModels, metaOf, orderOf, PANELS, sectionOf, STANDARD, txt, unitLabel, type Resolved } from "@/lib/configMeta";
import { Advanced } from "./Advanced";
import { Info } from "../Info";
import { isOff } from "@/lib/featureGates";

const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);

const AUTO = "routing.auto";

/** `routing.auto` et ses champs (`routing.auto.effort`…) forment UN réglage : un formulaire, enregistré d'un bloc. */
function collapseAuto(all: Record<string, ServerSetting>): [string, ServerSetting][] {
  const out: [string, ServerSetting][] = [];
  const val: Record<string, unknown> = {};
  let pending = false;
  let any = false;
  for (const [k, s] of Object.entries(all)) {
    if (k === AUTO) {
      any = true;
      pending ||= !!s.pending;
    } else if (k.startsWith(`${AUTO}.`)) {
      any = true;
      val[k.slice(AUTO.length + 1)] = s.value;
      pending ||= !!s.pending;
    } else out.push([k, s]);
  }
  if (any) out.push([AUTO, { value: Object.keys(val).length ? val : null, default: null, hot: false, pending }]);
  return out;
}

export type Entry = { key: string; s: ServerSetting; meta: Resolved; label: string; section: string; changed: boolean; pending: boolean };

/**
 * Les réglages courants d'abord, le reste derrière « Avancé ». Un réglage modifié ou en attente reste visible ;
 * sans aucun réglage courant dans la liste, tout s'affiche (rien à cacher derrière un bouton).
 */
export function splitAdvanced(items: Entry[]): { std: Entry[]; adv: Entry[] } {
  const std = items.filter((e) => STANDARD.has(e.key) || e.changed || e.pending);
  if (std.length === 0) return { std: items, adv: [] };
  return { std, adv: items.filter((e) => !std.includes(e)) };
}

/** Une liste de réglages : les courants, puis « Avancé ». `all` montre tout sans bouton (recherche, filtre). */
export function Rows({ items, row, all = false }: { items: Entry[]; row: (e: Entry) => React.ReactNode; all?: boolean }) {
  if (all) return <>{items.map(row)}</>;
  const { std, adv } = splitAdvanced(items);
  return (
    <>
      {std.map(row)}
      <Advanced count={adv.length}>{adv.map(row)}</Advanced>
    </>
  );
}

/** La valeur par défaut en clair : « Activé », « 30 secondes », « aucun », « (vide) ». */
function defaultText(m: Resolved, d: unknown): string {
  if (d === null || d === undefined) return tr("aucun");
  if (typeof d === "boolean") return d ? tr("Activé") : tr("Désactivé");
  if (typeof d === "number") {
    if (d === 0 && m.zero) return txt(m.zero);
    const u = unitLabel(m.unit);
    const h = humanValue(d, m.unit);
    return `${d}${u ? ` ${u}` : ""}${h ? ` (${h})` : ""}`;
  }
  if (typeof d === "string") {
    const o = m.options?.find(([v]) => v === d);
    return o ? txt(o[1]) : d === "" ? tr("(vide)") : d;
  }
  if (Array.isArray(d)) return d.length ? d.map((x) => (typeof x === "string" ? (m.options?.find(([v]) => v === x)?.[1] ? txt(m.options.find(([v]) => v === x)![1]) : x) : JSON.stringify(x))).join(", ") : tr("(vide)");
  return Object.keys(d as object).length ? JSON.stringify(d) : tr("(vide)");
}

/** Un réglage : libellé, aide, champ du bon type, retour au défaut. */
export function Setting({ e, error, onSave, onReset }: { e: Entry; error?: string; onSave: (v: unknown) => void; onReset: () => void }) {
  const { meta, s, label, key } = e;
  const wide = isWide(meta);
  const help = meta.help ? txt(meta.help) : "";
  return (
    <div className={`cfg-set${wide ? " wide" : ""}`} data-key={key}>
      <div className="cfg-set-head">
        <span className="label-row"><b title={key}>{label}</b>{help && <Info about={label}>{help}</Info>}</span>
        {s.hot && <span className="pill">{tr("immédiat")}</span>}
        {e.pending && <span className="pill paused" title={tr("En cours d'exécution : {0}", defaultText(meta, s.running))}>{tr("redémarrage en attente")}</span>}
        {e.changed && <span className="pill scheduled" title={tr("La valeur du fichier diffère du défaut du serveur.")}>{tr("personnalisé")}</span>}
      </div>
      <div className="cfg-set-ctl">
        <Field meta={meta} value={s.value} def={s.default} label={label} onSave={onSave} onReset={onReset} />
        <button className="btn cfg-reset" disabled={!e.changed} onClick={onReset} title={tr("Revenir à la valeur par défaut")} aria-label={tr("Revenir à la valeur par défaut : {0}", label)}>
          <Icon name="refresh" size={14} />
        </button>
      </div>
      {error && (
        <div className="cfg-set-err banner error" role="alert">
          {error}
        </div>
      )}
      {(e.pending || e.changed) && (
        <div className="muted small cfg-set-def">
          {e.pending && <div>{tr("En cours d'exécution : {0}", defaultText(meta, s.running))}</div>}
          {e.changed && <div>{tr("Par défaut : {0}", defaultText(meta, s.default))}</div>}
        </div>
      )}
    </div>
  );
}

/** Charge `config.yaml` et fournit les réglages décorés, l'enregistrement d'une clé et la bannière de redémarrage. */
export function useConfigEditor() {
  const cfg = useLoad(serverConfig);
  // Une erreur du serveur s'affiche sous le réglage qui l'a provoquée (la carte peut être longue).
  const [err, setErr] = useState<{ key: string; text: string } | null>(null);
  const entries = useMemo<Entry[]>(
    () =>
      collapseAuto(cfg.data?.settings ?? {})
        .filter(([key]) => !isChosenInModels(key))
        // A pending change stays shown, even hidden: the restart banner counts it.
        .filter(([key, s]) => s.pending || !isOff(key, (sw) => cfg.data?.settings[sw]?.value))
        .map(([key, s]) => {
          const meta = metaOf(key, s.value, s.default);
          return { key, s, meta, label: txt(meta.label), section: sectionOf(key), changed: !same(s.value, s.default), pending: !!s.pending };
        })
        .sort((a, b) => orderOf(a.key) - orderOf(b.key) || a.key.localeCompare(b.key)),
    [cfg.data],
  );
  const run = (key: string, f: Promise<unknown>) =>
    f
      .then((r) => {
        setErr(null);
        cfg.reload();
      })
      .catch((e) => setErr({ key, text: errorText(e) }));
  // The server refuses a change that deletes more conversations until it is confirmed (#187): it says how many.
  const save = (key: string, send: (confirm?: boolean) => Promise<unknown>) =>
    run(
      key,
      send().catch(async (e) => {
        const text = errorText(e);
        if (!text.includes("(confirm: true)")) throw e;
        if (!(await askConfirm({ title: tr("Supprimer davantage de conversations ?"), help: text.replace(/; confirm it \(confirm: true\)/, "."), ok: tr("Enregistrer"), danger: true }))) return;
        return send(true);
      }),
    );
  const pending = entries.filter((e) => e.pending).length;
  const banner = (
    <>
      <Err text={cfg.err} />
      {pending > 0 && (
        <div className="banner" role="status">
          {trn(pending, "{0} réglage écrit dans config.yaml attend un redémarrage du serveur pour s'appliquer.", "{0} réglages écrits dans config.yaml attendent un redémarrage du serveur pour s'appliquer.")}{" "}<RestartButton />
        </div>
      )}
    </>
  );
  const row = (e: Entry) =>
    e.key === AUTO ? (
      <div className="cfg-set wide" data-key={AUTO} key={`${AUTO}:${JSON.stringify(e.s.value)}`}>
        <div className="cfg-set-head">
          <span className="label-row"><b>{e.label}</b>{e.meta.help && <Info about={e.label}>{txt(e.meta.help)}</Info>}</span>
          {e.pending && <span className="pill paused">{tr("redémarrage en attente")}</span>}
          {e.changed && <span className="pill scheduled">{tr("personnalisé")}</span>}
        </div>
        <AutoRoutingForm value={e.s.value as Record<string, never> | null} pending={e.pending} onSave={(v) => run(AUTO, putServerConfig(AUTO, v))} onReset={() => run(AUTO, unsetServerConfig(AUTO))} />
        {err?.key === AUTO && <div className="cfg-set-err banner error" role="alert">{err.text}</div>}
      </div>
    ) : (
    <Setting key={`${e.key}:${JSON.stringify(e.s.value)}`} e={e} error={err?.key === e.key ? err.text : undefined} onSave={(v) => save(e.key, (c) => putServerConfig(e.key, v, c))} onReset={() => save(e.key, (c) => unsetServerConfig(e.key, c))} />
    );
  return { entries, banner, row, loaded: !!cfg.data, pending };
}

/** Un écran de configuration dédié à un thème : seuls les réglages dont la clé passe `match`, dans l'ordre de l'éditeur général. */
export function ConfigPanel({ title, help, match, groups }: { title: string; help: string; match: (key: string) => boolean; groups?: { label: string; match: (key: string) => boolean }[] }) {
  const ed = useConfigEditor();
  const mine = ed.entries.filter((e) => match(e.key));
  const sections = groups
    ? groups.map((g) => ({ label: g.label, items: mine.filter((e) => g.match(e.key)) })).filter((g) => g.items.length)
    : [{ label: "", items: mine }];
  return (
    <section className="panel form cfg-editor">
      <div className="card-title">{title} <Info about={title}>{help} {tr("Un changement s'applique au redémarrage du serveur, sauf les réglages marqués « immédiat ».")}</Info></div>
      {ed.banner}
      {ed.loaded && mine.length === 0 && <p className="muted">{tr("Aucun réglage ne correspond.")}</p>}
      {sections.map((g) => (
        <div key={g.label} className="cfg-section">
          {g.label && <h3 className="cfg-section-title" aria-level={2}>{g.label}</h3>}
          <Rows items={g.items} row={ed.row} />
        </div>
      ))}
    </section>
  );
}

/** L'écran dédié d'un thème, glissé dans l'onglet où on le cherche. Réservé aux administrateurs : le serveur refuse la configuration aux autres. */
export function ThemePanel({ id }: { id: keyof typeof PANELS }) {
  const [admin, setAdmin] = useState(false);
  useEffect(() => {
    getRole().then((r) => setAdmin(r.role === "admin")).catch(() => undefined);
  }, []);
  if (!admin) return null;
  const p = PANELS[id];
  return <ConfigPanel title={txt(p.title)} help={txt(p.help)} match={p.match} />;
}
