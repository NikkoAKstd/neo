"use client";

import { tr } from "@/lib/i18n";
import { useEffect, useState } from "react";
import { Err, useLoad } from "./common";
import { Icon } from "../Icon";
import { studioInfo, studioInstall, type StudioEditorInfo } from "@/lib/settings";
import { errorText } from "@/lib/rpc";
import { Info } from "../Info";

type Id = "drawio" | "mermaid" | "excalidraw" | "ffmpeg";
const EDITORS: Array<{ id: Id; name: string; what: () => string; offline: string }> = [
  {
    id: "drawio",
    name: "draw.io",
    what: () => tr("Diagrammes (UML, schémas d'architecture, flux). Release officielle de jgraph, environ 50 Mo depuis github.com, empreinte SHA-256 vérifiée."),
    offline: "neo studio install drawio --from draw.war",
  },
  {
    id: "mermaid",
    name: "Mermaid",
    what: () => tr("Diagrammes décrits en texte (flux, séquences, classes, Gantt). Paquet npm officiel, environ 5 Mo depuis registry.npmjs.org, empreinte SHA-512 vérifiée."),
    offline: "neo studio install mermaid --from <dossier>",
  },
  {
    id: "excalidraw",
    name: "Excalidraw",
    what: () => tr("Tableau blanc au trait dessiné à la main. Paquets npm officiels, environ 12 Mo depuis registry.npmjs.org, empreintes SHA-512 vérifiées."),
    offline: "neo studio install excalidraw --from <dossier>",
  },
  {
    id: "ffmpeg",
    name: "ffmpeg",
    what: () => tr("Montage vidéo (découpe rapide, vitesse, son, filtres, compression, GIF, audio). ffmpeg en WebAssembly, paquet npm officiel, environ 21 Mo depuis registry.npmjs.org, empreinte SHA-512 vérifiée."),
    offline: "neo studio install ffmpeg --from <dossier>",
  },
];

/**
 * Studio : les éditeurs embarqués dans la WebUI. Le serveur les télécharge à la demande (sources officielles,
 * empreintes épinglées vérifiées avant l'installation) : rien n'est livré avec l'application, et rien n'appelle
 * un service externe une fois installé.
 */
export function StudioPanel() {
  const info = useLoad(studioInfo);
  const [err, setErr] = useState("");
  const [busy, setBusy] = useState<Id | null>(null);
  const data = info.data;
  const installing = busy !== null || (data !== null && data !== undefined && EDITORS.some((e) => data[e.id].state === "installing"));

  // Pendant l'installation (téléchargement, extraction), on relit l'état toutes les 2 s.
  useEffect(() => {
    if (!installing) return;
    const t = setInterval(() => {
      info.reload();
    }, 2000);
    return () => clearInterval(t);
  }, [installing, info.reload]);
  useEffect(() => {
    if (!busy || !data) return;
    const d = data[busy];
    if (d.state !== "installing" && (d.installed || d.error)) setBusy(null);
  }, [busy, data]);

  const install = async (id: Id) => {
    setBusy(id);
    setErr("");
    try {
      await studioInstall(id);
      info.reload();
    } catch (e) {
      setErr(errorText(e));
      setBusy(null);
    }
  };
  return (
    <section className="panel form">
      <div className="card-title">{tr("Studio")} <Info about={tr("Studio")}>{tr("Les éditeurs du Studio tournent dans la page, sans aucun appel vers un service externe. Chacun se télécharge une fois, ici.")}</Info></div>
      <Err text={err || info.err} />
      {data &&
        EDITORS.map((ed) => {
          const d: StudioEditorInfo = data[ed.id];
          const current = d.installed === d.wanted;
          const running = busy === ed.id || d.state === "installing";
          return (
            <div key={ed.id} className="studio-editor-row">
              <div className="small">
                <b>{ed.name}</b>{" "}
                {d.installed ? (
                  <>
                    {d.installed} <span className="badge">{current ? tr("installé") : tr("à mettre à jour")}</span>
                  </>
                ) : (
                  <span className="muted">{tr("non installé")}</span>
                )}{" "}
                <Info about={ed.name}>{ed.what()}{" "}{tr("Sans accès au réseau : ")}<code>{ed.offline}</code>.</Info>
              </div>
              {d.state === "failed" && d.error && <div className="banner error" role="alert">{d.error}</div>}
              {running && <div className="muted small">{tr("Téléchargement et installation en cours…")}</div>}
              {!current && (
                <div className="row-actions">
                  <button type="button" className="btn primary" disabled={installing} onClick={() => install(ed.id)}>
                    <Icon name="download" size={15} /> {d.installed ? tr("Mettre à jour {0}", ed.name) : tr("Installer {0}", ed.name)} {d.wanted}
                  </button>
                </div>
              )}
            </div>
          );
        })}
    </section>
  );
}
