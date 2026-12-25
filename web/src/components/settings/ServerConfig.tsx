"use client";

import { tr, trn } from "@/lib/i18n";
import { useMemo, useState } from "react";
import { Rows, useConfigEditor } from "./ConfigPanel";
import { Icon } from "../Icon";
import { SECTIONS, txt } from "@/lib/configMeta";
import type { Entry } from "./ConfigPanel";
import { Info } from "../Info";

type Filter = "all" | "changed" | "pending" | "hot";

/** Éditeur guidé de `config.yaml` (administrateur) : par thème, un champ adapté à chaque réglage, une clé à la fois validée par le serveur, l'ancien fichier gardé en `.bak`. */
export function ServerConfig() {
  const { entries, banner, row } = useConfigEditor();
  const [q, setQ] = useState("");
  const [filter, setFilter] = useState<Filter>("all");
  const [current, setCurrent] = useState(SECTIONS[0]!.id);
  const needle = q.trim().toLowerCase();
  const matches = (e: Entry) => {
    if (filter === "changed" && !e.changed) return false;
    if (filter === "pending" && !e.pending) return false;
    if (filter === "hot" && !e.s.hot) return false;
    if (!needle) return true;
    return `${e.label} ${e.meta.help ? txt(e.meta.help) : ""} ${e.key}`.toLowerCase().includes(needle);
  };
  const shown = useMemo(() => entries.filter(matches), [entries, needle, filter]); // eslint-disable-line react-hooks/exhaustive-deps
  const searching = !!needle || filter !== "all";
  const counts = useMemo(() => {
    const out: Record<string, { all: number; shown: number; changed: number }> = {};
    for (const e of entries) {
      const c = (out[e.section] ??= { all: 0, shown: 0, changed: 0 });
      c.all++;
      if (e.changed) c.changed++;
    }
    for (const e of shown) out[e.section]!.shown++;
    return out;
  }, [entries, shown]);
  const nChanged = entries.filter((e) => e.changed).length;
  const nPending = entries.filter((e) => e.pending).length;
  const nHot = entries.filter((e) => e.s.hot).length;
  // Sans recherche : la section choisie seule ; avec une recherche ou un filtre : toutes celles qui ont des résultats.
  const visible = SECTIONS.filter((s) => (searching ? (counts[s.id]?.shown ?? 0) > 0 : s.id === current));

  return (
    <section className="panel form cfg-editor">
      <div className="card-title">{tr("Configuration du serveur")} <Info about={tr("Configuration du serveur")}>{tr("Les réglages de")}{" "}<code>config.yaml</code>{tr(", par thème. Chaque modification est validée par le serveur avant d'être écrite (l'ancien fichier reste en")}{" "}<code>config.yaml.bak</code>{tr(", les commentaires sont perdus). Attention à « Accès et sécurité » : une erreur peut vous fermer la porte.")}{" "}{tr("Un changement s'applique au redémarrage du serveur, sauf les réglages marqués « immédiat ».")}</Info></div>
      {banner}
      <div className="cfg-bar">
        <div className="search">
          <Icon name="search" size={15} />
          <input aria-label={tr("Rechercher un réglage")} placeholder={tr("Rechercher un réglage…")} value={q} onChange={(e) => setQ(e.target.value)} />
        </div>
        <div className="cfg-filters" role="group" aria-label={tr("Filtrer les réglages")}>
          <button type="button" className={`chip${filter === "all" ? " on" : ""}`} aria-pressed={filter === "all"} onClick={() => setFilter("all")}>
            {tr("Tous")} <span className="muted">{entries.length}</span>
          </button>
          <button type="button" className={`chip${filter === "changed" ? " on" : ""}`} aria-pressed={filter === "changed"} onClick={() => setFilter(filter === "changed" ? "all" : "changed")}>
            {tr("Personnalisés")} <span className="muted">{nChanged}</span>
          </button>
          {nPending > 0 && (
            <button type="button" className={`chip${filter === "pending" ? " on" : ""}`} aria-pressed={filter === "pending"} onClick={() => setFilter(filter === "pending" ? "all" : "pending")}>
              {tr("En attente")} <span className="muted">{nPending}</span>
            </button>
          )}
          <button type="button" className={`chip${filter === "hot" ? " on" : ""}`} aria-pressed={filter === "hot"} onClick={() => setFilter(filter === "hot" ? "all" : "hot")}>
            {tr("Immédiats")} <span className="muted">{nHot}</span>
          </button>
        </div>
      </div>
      <div className="cfg-layout">
        <nav className="cfg-nav" aria-label={tr("Thèmes de la configuration")}>
          {SECTIONS.map((s) => {
            const c = counts[s.id];
            if (!c) return null;
            const n = searching ? c.shown : c.all;
            const on = searching ? n > 0 : s.id === current;
            return (
              <button key={s.id} type="button" className={`cfg-nav-item${on ? " on" : ""}`} aria-current={!searching && s.id === current ? "true" : undefined} disabled={searching && n === 0} onClick={() => { setCurrent(s.id); if (searching) { setQ(""); setFilter("all"); } }}>
                <Icon name={s.icon} size={15} />
                <span className="cfg-nav-label">{txt(s.label)}</span>
                {c.changed > 0 && <span className="cfg-nav-dot" title={trn(c.changed, "{0} personnalisé", "{0} personnalisés")} />}
                <span className="muted small cfg-nav-n">{n}</span>
              </button>
            );
          })}
        </nav>
        <div className="cfg-main">
          {visible.length === 0 && <p className="muted">{tr("Aucun réglage ne correspond.")}</p>}
          {visible.map((sec) => (
            <div key={sec.id} className="cfg-section">
              <h3 className="cfg-section-title" aria-level={2}>{txt(sec.label)} <Info about={txt(sec.label)}>{txt(sec.help)}</Info></h3>
              <Rows items={shown.filter((e) => e.section === sec.id)} row={row} all={searching} />
            </div>
          ))}
        </div>
      </div>
    </section>
  );
}
