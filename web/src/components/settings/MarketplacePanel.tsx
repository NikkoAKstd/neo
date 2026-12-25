"use client";

import { askConfirm } from "../Dialogs";
import { tr } from "@/lib/i18n";
import { useEffect, useState } from "react";
import { Err, Note, reveal, useLoad } from "./common";
import {
  marketplaceAdd,
  marketplaceInstall,
  marketplacePlugins,
  marketplaceRemove,
  marketplaces,
  cautionFindings,
  type CautionFinding,
  type MarketEntry,
  type MarketPage,
  type MarketTier,
} from "@/lib/settings";
import { errorText } from "@/lib/rpc";
import { Info } from "../Info";

const TIER: Record<MarketTier, { label: string; cls: string }> = {
  official: { label: tr("Officiel"), cls: "running" },
  verified: { label: tr("Vérifié"), cls: "running" },
  community: { label: tr("Communauté"), cls: "" },
  unverified: { label: tr("Non vérifié"), cls: "paused" },
};

const PAGE = 60;

/** Parcourt les marketplaces (Hermes Agent, Claude Code, les vôtres) et installe un plugin, désactivé. */
export function MarketplacePanel({ onInstalled, installed }: { onInstalled: () => void; installed: string }) {
  const list = useLoad(marketplaces);
  const [sel, setSel] = useState("");
  const [q, setQ] = useState("");
  const [tier, setTier] = useState("");
  const [category, setCategory] = useState("");
  const [page, setPage] = useState<MarketPage | null>(null);
  const [loading, setLoading] = useState(false);
  const [offset, setOffset] = useState(0);
  const [err, setErr] = useState("");
  const [msg, setMsg] = useState("");
  const [caution, setCaution] = useState<{ entry: MarketEntry; findings: CautionFinding[] } | null>(null);
  const [adding, setAdding] = useState(false);
  const [busy, setBusy] = useState("");
  const [form, setForm] = useState({ label: "", format: "claude", where: "" });

  const sources = list.data?.marketplaces ?? [];
  const current = sources.find((s) => s.id === sel) ?? sources[0];
  const closed = list.data ? !list.data.install_enabled : false;

  useEffect(() => {
    if (!current) return;
    let live = true;
    setLoading(true);
    const t = setTimeout(() => {
      marketplacePlugins(current.id, { q: q.trim(), tier, category, offset })
        .then((p) => {
          if (live) {
            setPage(p);
            setErr("");
          }
        })
        .catch((e) => live && (setPage(null), setErr(errorText(e))))
        .finally(() => live && setLoading(false));
    }, q ? 250 : 0);
    return () => {
      live = false;
      clearTimeout(t);
    };
    // `installed` : un plugin désinstallé plus haut redevient installable ici.
  }, [current?.id, q, tier, category, offset, installed]); // eslint-disable-line react-hooks/exhaustive-deps

  const pick = (id: string) => {
    setCaution(null);
    setSel(id);
    setTier("");
    setCategory("");
    setOffset(0);
    setPage(null);
    setMsg("");
  };

  const install = async (e: MarketEntry, acceptCaution = false) => {
    if (!current) return;
    const unverified = e.tier === "unverified";
    if (!acceptCaution && unverified && !(await askConfirm({ title: tr("Installer {0} depuis une source non vérifiée ?", e.name), help: tr("« {0} » n'est pas vérifiée : c'est du code tiers que personne n'a relu. Il est installé désactivé.", current.label), ok: tr("Installer quand même"), danger: true }))) return;
    setMsg("");
    setCaution(null);
    setBusy(e.name);
    try {
      const r = await marketplaceInstall(current.id, e.name, unverified, acceptCaution);
      setMsg(tr("{0} installé (désactivé{1}). Activez-le dans la liste ci-dessus.{2}", r.name, r.pinned ? `, commit ${r.revision}` : ", non épinglé à un commit", r.warnings.length ? ` ${r.warnings.join(" ")}` : ""));
      setErr("");
      onInstalled();
      setPage((p) => p && { ...p, entries: p.entries.map((x) => (x.name === e.name ? { ...x, installed: true } : x)) });
    } catch (x) {
      const findings = cautionFindings(x);
      if (findings) {
        setErr("");
        setCaution({ entry: e, findings });
      } else setErr(errorText(x));
    } finally {
      setBusy("");
    }
  };

  const add = async () => {
    const where = form.where.trim();
    const isUrl = where.startsWith("https://");
    try {
      const m = await marketplaceAdd({ label: form.label.trim(), format: form.format, ...(isUrl ? { url: where } : { repo: where }) });
      setForm({ label: "", format: "claude", where: "" });
      setAdding(false);
      list.reload();
      pick(m.id);
    } catch (x) {
      setErr(errorText(x));
    }
  };

  return (
    <section className="panel form">
      <div className="card-title">{tr("Marketplace")} <Info about={tr("Marketplace")}>{tr("Un plugin installé arrive toujours désactivé, après une analyse statique. Un plugin au format Claude Code n'est pas forcément compatible : l'installation le dit si son manifeste n'est pas reconnu.")}</Info></div>
      <Err text={err || list.err} />
      <Note text={msg} />
      {closed && (
        <div className="banner">
          <span>{tr("L'installation est fermée.")} <Info about={tr("L'installation est fermée.")}>{tr("Pour l'ouvrir :")}{" "}<code>plugins.install.enabled: true</code>{" "}{tr("dans")}{" "}<code>config.yaml</code>{tr(", puis redémarrez le serveur. Vous pouvez déjà parcourir les catalogues.")}</Info></span>
        </div>
      )}
      <div className="chips">
        <div role="tablist" aria-label={tr("Marketplaces")} style={{ display: "contents" }}>
        {sources.map((s) => (
          <button key={s.id} type="button" role="tab" aria-selected={s.id === current?.id} className={`chip${s.id === current?.id ? " on" : ""}`} onClick={() => pick(s.id)}>
            {s.label}
          </button>
        ))}
        </div>
        <button type="button" className="chip" onClick={() => setAdding((a) => !a)}>
          {tr("+ Ajouter")}
        </button>
      </div>
      {adding && (
        <form
          className="stack"
          onSubmit={(e) => {
            e.preventDefault();
            void add();
          }}
        >
          <div className="composer inline">
            <input className="input" value={form.label} placeholder={tr("Nom")} aria-label={tr("Nom de la marketplace")} onChange={(e) => setForm({ ...form, label: e.target.value })} />
            <select className="input" value={form.format} aria-label={tr("Format")} onChange={(e) => setForm({ ...form, format: e.target.value })}>
              <option value="claude">{tr("Format Claude Code")}</option>
              <option value="hermes">{tr("Format Hermes Agent")}</option>
            </select>
          </div>
          <div className="composer inline">
            <input className="input" value={form.where} placeholder={tr("propriétaire/dépôt ou https://…/marketplace.json")} aria-label={tr("Dépôt GitHub ou adresse")} onChange={(e) => setForm({ ...form, where: e.target.value })} />
            <button className="btn" disabled={!form.label.trim() || !form.where.trim()}>
              {tr("Ajouter")}
            </button>
          </div>
          <p className="muted small">
            {tr("Une source ajoutée est")}{" "}<b>{tr("non vérifiée")}</b>{" "}{tr(": chaque installation demande confirmation. Format Claude Code : un")}{" "}<code>.claude-plugin/marketplace.json</code>{" "}{tr("; format Hermes Agent : un dossier")}{" "}<code>plugin-catalog/</code>{" "}{tr("dans un dépôt GitHub.")}
          </p>
        </form>
      )}
      {current && (
        <div className="muted small">
          {current.origin}
          {!current.builtin && (
            <>
              {" · "}
              <button
                type="button"
                className="btn ghost"
                onClick={() => void askConfirm({ title: tr("Retirer la marketplace « {0} » ?", current.label), help: tr("Les plugins déjà installés restent."), ok: tr("Retirer"), danger: true }).then((ok) => void (ok && marketplaceRemove(current.id).then(() => (list.reload(), pick(""))).catch((x) => setErr(errorText(x)))))}
              >
                {tr("Retirer")}
              </button>
            </>
          )}
        </div>
      )}
      <div className="composer inline">
        <input className="input" type="search" value={q} placeholder={tr("Rechercher un plugin…")} aria-label={tr("Rechercher dans la marketplace")} onChange={(e) => (setQ(e.target.value), setOffset(0))} />
        {page && Object.keys(page.tiers).length > 1 && (
          <select className="input" value={tier} aria-label={tr("Niveau de confiance")} onChange={(e) => (setTier(e.target.value), setOffset(0))}>
            <option value="">{tr("Tous les niveaux")}</option>
            {(Object.keys(page.tiers) as MarketTier[]).map((t) => (
              <option key={t} value={t}>
                {TIER[t].label} ({page.tiers[t]})
              </option>
            ))}
          </select>
        )}
        {page && page.categories.length > 0 && (
          <select className="input" value={category} aria-label={tr("Catégorie")} onChange={(e) => (setCategory(e.target.value), setOffset(0))}>
            <option value="">{tr("Toutes les catégories")}</option>
            {page.categories.map((c) => (
              <option key={c} value={c}>
                {c}
              </option>
            ))}
          </select>
        )}
      </div>
      {caution && (
        <div ref={reveal} className="banner warn caution-box" role="alertdialog" aria-label={tr("Analyse de sécurité")}>
          <b>{tr("L'analyse de sécurité signale")}{" "}{caution.entry.name}.</b>{" "}{tr("À lire avant d'accepter :")}
          <ul className="caution-list">
            {caution.findings.map((f, i) => (
              <li key={i}>
                <span className="pill paused">{f.severity}</span> <code>{f.file}:{f.line}</code> <span className="muted small">{f.description}</span>
              </li>
            ))}
          </ul>
          <div className="card-actions">
            <button className="btn" onClick={() => void install(caution.entry, true)}>{tr("Installer quand même (désactivé)")}</button>
            <button className="btn ghost" onClick={() => setCaution(null)}>{tr("Annuler")}</button>
          </div>
        </div>
      )}
      <ul className="rows market-rows">
        {(page?.entries ?? []).map((e) => (
          <li key={e.name}>
            <div className="row-main static">
              <span>
                <b>{e.name}</b> {e.version && <span className="muted small">v{e.version}</span>} <span className={`pill ${TIER[e.tier].cls}`}>{TIER[e.tier].label}</span>
                {e.category && <span className="muted small"> · {e.category}</span>}
              </span>
              <span className="muted small clamp">{e.description}</span>
              {e.unsupported_reason && <span className="muted small">{tr("Non installable ici :")}{" "}{e.unsupported_reason}</span>}
            </div>
            {e.installed ? (
              <span className="muted small">{tr("Installé")}</span>
            ) : (
              <button className="btn" disabled={!e.installable || closed || !!busy} title={closed ? tr("Installation fermée (plugins.install.enabled)") : e.unsupported_reason ?? undefined} onClick={() => void install(e)}>
                {busy === e.name ? tr("Installation…") : tr("Installer")}
              </button>
            )}
          </li>
        ))}
        {page && page.entries.length === 0 && <li className="muted pad">{tr("Aucun plugin ne correspond.")}</li>}
        {!page && loading && <li className="muted pad">{tr("Chargement du catalogue…")}</li>}
      </ul>
      {page && page.total > PAGE && (
        <div className="card-actions">
          <button className="btn ghost" disabled={offset === 0} onClick={() => setOffset(Math.max(0, offset - PAGE))}>
            {tr("Précédents")}
          </button>
          <span className="muted small">
            {offset + 1}–{Math.min(offset + PAGE, page.total)}{" "}{tr("sur")}{" "}{page.total}
          </span>
          <button className="btn ghost" disabled={offset + PAGE >= page.total} onClick={() => setOffset(offset + PAGE)}>
            {tr("Suivants")}
          </button>
        </div>
      )}
    </section>
  );
}
