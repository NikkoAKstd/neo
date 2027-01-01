"use client";

import { toolsetLabel } from "@/lib/serverText";
import { colon, tr } from "@/lib/i18n";
import { ThemePanel } from "./ConfigPanel";
import { UpdatePanel } from "./UpdatePanel";
import { StudioPanel } from "./StudioPanel";
import { DoctorPanel } from "./DoctorPanel";
import { BackupPanel } from "./BackupPanel";
import { SemanticPanel } from "./SemanticPanel";
import { ImportPanel } from "./ImportPanel";
import { EngineAuthPanel } from "./EngineAuthPanel";
import { AutomationsPanel } from "./AutomationsPanel";
import { AnnouncePanel } from "./AnnouncePanel";
import { RestartButton } from "./RestartButton";
import { useEffect } from "react";
import { Err, Stat, useLoad } from "./common";
import { mib, stats, status, toolsets } from "@/lib/settings";
import { Info } from "../Info";
import { Advanced } from "./Advanced";

type Components = Record<string, { status: string }>;

// « gateway » n'existe pas ici : le serveur l'annonce « degraded » pour les clients qui l'attendent. L'afficher en rouge
// faisait croire à une panne.
const PART: Record<string, string> = { dashboard: tr("interface"), platforms: tr("plateformes"), storage: tr("stockage") };

export function SystemTab() {
  const s = useLoad(stats);
  const st = useLoad(status);
  const ts = useLoad(toolsets);
  useEffect(() => {
    const t = setInterval(() => !document.hidden && s.reload(), 5000);
    return () => clearInterval(t);
  }, [s.reload]);
  const comps = (st.data?.components ?? {}) as Components;
  return (
    <div className="stack-lg">
      <Err text={s.err || st.err || ts.err} />
      {s.data && (
        <div className="stats">
          <Stat label={tr("mémoire du serveur")} value={mib(s.data.rss_bytes)} />
          <Stat label={tr("base de données")} value={mib(s.data.db_bytes)} />
          <Stat label={tr("connexions")} value={String(s.data.connections)} />
          <Stat label={tr("tours en cours")} value={String(s.data.running_turns)} />
          <Stat label={tr("serveurs MCP vivants")} value={String(s.data.mcp_live)} />
        </div>
      )}
      <section className="panel form">
        <div className="card-title">{tr("Serveur")} <Info about={tr("Serveur")}>{tr("Le redémarrage relit")}{" "}<code>config.yaml</code>{" "}{tr("; il suppose un superviseur qui relance le serveur (l'unité systemd le fait : sortie 75,")}{" "}<code>Restart=on-failure</code>).</Info></div>
        <div className="muted small">
          {tr("version")}{" "}{String(st.data?.version ?? "?")}{" "}{tr("· identifiant")}{" "}{String(st.data?.install_id ?? "—")}
        </div>
        <ul className="folders">
          {Object.entries(comps).filter(([k]) => k !== "gateway").map(([k, v]) => (
            <li key={k} className="small">
              {PART[k] ?? k}{colon()}<span className={v.status === "ok" ? "t-ok" : "error"}>{v.status === "ok" ? "ok" : v.status === "degraded" ? tr("dégradé") : v.status}</span>
            </li>
          ))}
        </ul>
        <div className="form">
          <div>
            <RestartButton />
          </div>
          <AnnouncePanel />
        </div>
      </section>
      <EngineAuthPanel />
      <UpdatePanel />
      <StudioPanel />
      <DoctorPanel />
      <SemanticPanel />
      <BackupPanel />
      <Advanced>
      <AutomationsPanel />
      <ImportPanel />
      <section className="panel form">
        <div className="card-title">{tr("Jeux d'outils")} <Info about={tr("Jeux d'outils")}>{tr("Lecture seule : les outils s'activent dans")}{" "}<code>config.yaml</code> (<code>tools.enabled</code>{tr(", démon d'outils).")}</Info></div>
        <ul className="rows">
          {(ts.data ?? []).map((t) => (
            <li key={t.name}>
              <div className="row-main static">
                <span>
                  <b>{toolsetLabel(t.name, t.label)}</b> <span className={`pill ${t.enabled ? "scheduled" : ""}`}>{t.enabled ? tr("actif") : tr("inactif")}</span>
                </span>
                <span className="muted small">{t.tools.join(", ")}</span>
              </div>
            </li>
          ))}
        </ul>
      </section>
      <ThemePanel id="system" />
      </Advanced>
    </div>
  );
}
