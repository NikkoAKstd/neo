"use client";

import { askConfirm } from "../Dialogs";
import { tr } from "@/lib/i18n";
import { Menu } from "../Menu";
import { ThemePanel } from "./ConfigPanel";
import { DocPanel } from "../Doc";
import { useState } from "react";
import { Err, reveal, Switch, useLoad } from "./common";
import { actionStatus, curator, curatorRun, hubInstall, hubSearch, hubUninstall, deleteSkill, listSkills, skillContent, skillLifecycle, toggleSkill, type HubHit } from "@/lib/settings";
import { HttpError } from "@/lib/api";
import { errorText } from "@/lib/rpc";
import { CommandsPanel } from "./CommandsPanel";
import { SKILL_STATES, SkillReview } from "./SkillReview";
import { HubSources, HubUpdates, ProposalsPanel, ScanButton } from "./SkillsExtras";
import { Info } from "../Info";

export function SkillsTab() {
  const skills = useLoad(listSkills);
  const cur = useLoad(curator);
  const lifecycle = useLoad(skillLifecycle);
  const [review, setReview] = useState("");
  const [view, setView] = useState<{ name: string; text: string } | null>(null);
  const [q, setQ] = useState("");
  const [hits, setHits] = useState<HubHit[] | null>(null);
  const [searching, setSearching] = useState(false);
  const [closed, setClosed] = useState(false);
  const [log, setLog] = useState("");
  const [err, setErr] = useState("");

  const reload = () => {
    skills.reload();
    lifecycle.reload();
  };
  const run = (fn: () => Promise<unknown>) => fn().then(reload).catch((e) => setErr(errorText(e)));
  const records = new Map((lifecycle.data ?? []).map((r) => [r.name, r]));

  const install = async (id: string) => {
    setLog(tr("Installation…"));
    try {
      const { name } = await hubInstall(id);
      for (let i = 0; i < 40; i++) {
        const s = await actionStatus(name);
        setLog(s.lines.slice(-6).join("\n") || "…");
        if (!s.running) {
          setLog((l) => `${l}\n${s.exit_code === 0 ? tr("Terminé : le skill arrive désactivé, activez-le ci-dessous.") : tr("Échec (code {0}).", s.exit_code)}`);
          break;
        }
        if (i === 39) setLog((l) => `${l}\n${tr("L'installation continue sur le serveur : rechargez la page dans un moment pour la voir.")}`);
        await new Promise((r) => setTimeout(r, 1000));
      }
      skills.reload();
    } catch (e) {
      setErr(errorText(e));
    }
  };

  return (
    <div className="stack-lg">
      <CommandsPanel />
      <Err text={err || skills.err} />
      <section className="panel form">
        <div className="card-title">{tr("Skills de l'hôte ({0})", skills.data?.length ?? 0)}</div>
        <ul className="rows">
          {(skills.data ?? []).map((s) => (
            <li key={s.name}>
              <button className="row-main" onClick={() => skillContent(s.name).then((text) => setView({ name: s.name, text })).catch((e) => setErr(errorText(e)))}>
                <span>
                  <b>{s.name}</b> {s.category ? <span className="pill">{s.category}</span> : null}
                  {records.has(s.name) && records.get(s.name)?.state !== "active" ? <span className="pill paused">{tr(SKILL_STATES[records.get(s.name)!.state] ?? records.get(s.name)!.state)}</span> : null}
                </span>
                <span className="muted small clamp">{s.description}</span>
              </button>
              <Switch on={s.enabled} label={tr("Activer {0}", s.name)} onChange={(v) => void run(() => toggleSkill(s.name, v))} />
              {s.provenance === "hub" && (
                <button className="btn" onClick={() => void askConfirm({ title: tr("Désinstaller {0} ?", s.name), ok: tr("Désinstaller"), danger: true }).then((ok) => void (ok && run(() => hubUninstall(s.name))))}>
                  {tr("Retirer")}
                </button>
              )}
              {s.provenance !== "hub" && (
                <Menu
                  label={tr("Actions du skill {0}", s.name)}
                  items={[...(records.has(s.name) ? [{ label: tr("Revue et historique"), icon: "shield" as const, onSelect: () => setReview(s.name) }] : []), { label: tr("Supprimer"), icon: "trash", danger: true, onSelect: () => void askConfirm({ title: tr("Supprimer le skill {0} ?", s.name), help: tr("Une sauvegarde est gardée dans le dossier des skills (.backups)."), ok: tr("Supprimer"), danger: true }).then((ok) => void (ok && run(() => deleteSkill(s.name)))) }]}
                />
              )}
            </li>
          ))}
          {skills.data?.length === 0 && <li className="muted pad">{tr("Aucun skill.")} <Info about={tr("Aucun skill.")}>{tr("Déposez-les dans")}{" "}<code>&lt;données&gt;/skills/&lt;nom&gt;/SKILL.md</code>{" "}{tr("ou installez-en depuis le hub.")}</Info></li>}
        </ul>
      </section>
      {review && (
        <div key={review} ref={reveal}>
          <SkillReview name={review} onChanged={reload} onClose={() => setReview("")} />
        </div>
      )}
      {view && (
        <div key={view.name} ref={reveal}>
        <DocPanel
          key={view.name}
          label={tr("Skill {0}", view.name)}
          title={`${view.name}/SKILL.md`}
          markdown
          readOnly
          value={view.text}
          actions={
            <button type="button" className="btn ghost" onClick={() => setView(null)}>
              {tr("Fermer")}
            </button>
          }
        />
        </div>
      )}
      <section className="panel form">
        <div className="card-title">{tr("Hub")} <Info about={tr("Hub")}>{tr("Un skill installé arrive désactivé ; il est scanné avant installation.")}</Info></div>
        <form
          className="composer inline"
          onSubmit={(e) => {
            e.preventDefault();
            setHits(null);
            setErr("");
            setSearching(true);
            hubSearch(q)
              .then((r) => (setHits(r.results), setClosed(false)))
              // Hub fermé (réglage par défaut) : le serveur répond comme si la route n'existait pas.
              .catch((x) => (x instanceof HttpError && x.status === 404 ? setClosed(true) : setErr(errorText(x))))
              .finally(() => setSearching(false));
          }}
        >
          <input className="input" value={q} placeholder={tr("Rechercher un skill…")} onChange={(e) => setQ(e.target.value)} />
          <button className="btn" disabled={!q.trim() || searching}>{searching ? tr("Recherche…") : tr("Chercher")}</button>
        </form>
        {hits && hits.length === 0 && <div className="muted small">{tr("Aucun résultat.")}</div>}
        {closed && <div className="banner" role="status">{tr("Le hub de skills est fermé.")} <Info about={tr("Le hub de skills est fermé.")}>{tr("Un administrateur l'ouvre avec « Hub de skills », plus bas sur cette page.")}</Info></div>}
        <ul className="rows">
          {(hits ?? []).map((h) => (
            <li className="hub-hit" key={h.identifier ?? h.name}>
              <div className="row-main static">
                <span>
                  <b>{h.name ?? h.identifier}</b> <span className="muted small">{h.source}</span>
                </span>
                <span className="muted small clamp">{h.description}</span>
              </div>
              <ScanButton hit={h} />
              <button className="btn" onClick={() => h.identifier && void install(h.identifier)}>
                {tr("Installer")}
              </button>
            </li>
          ))}
        </ul>
        {!hits && <HubSources onInstall={(id) => void install(id)} />}
        <HubUpdates onDone={skills.reload} />
        {log && <pre className="cmd">{log}</pre>}
      </section>
      <section className="panel form">
        <div className="card-title">{tr("Curateur")}</div>
        <div className="muted small">
          {cur.data ? (cur.data.enabled ? tr("actif · {0} proposition(s) en attente", cur.data.pending) : tr("éteint (skills.curator dans config.yaml)")) : "…"}
        </div>
        <div className="card-actions">
          <button className="btn" disabled={!cur.data?.enabled} onClick={() => curatorRun().then(() => setLog(tr("Cycle lancé en fond."))).catch((e) => setErr(errorText(e)))}>
            {tr("Lancer un cycle")}
          </button>
        </div>
      </section>
      <ProposalsPanel onChanged={() => { skills.reload(); cur.reload(); }} />
      <ThemePanel id="skills" />
    </div>
  );
}
