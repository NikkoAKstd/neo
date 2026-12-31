"use client";

import { tr } from "@/lib/i18n";
import { useState } from "react";
import { agentName } from "@/lib/agentName";
import { errorText } from "@/lib/rpc";
import { profiles } from "@/lib/settings";
import { listShares, setShare, type Access, type Shares } from "@/lib/shareFolder";
import { Info } from "../Info";
import { Err, useLoad } from "./common";

/** Les dossiers de `~/neo-share`, et les agents à qui chacun est ouvert. */
export function ShareFolderTab() {
  const shares = useLoad(listShares);
  const agents = useLoad(profiles);
  // Ce qu'un changement a renvoyé remplace la première lecture.
  const [changed, setChanged] = useState<Shares | null>(null);
  const [busy, setBusy] = useState("");
  const [err, setErr] = useState("");
  const data = changed ?? shares.data;

  const change = async (folder: string, agent: string, access: Access) => {
    setBusy(`${folder}/${agent}`);
    setErr("");
    try {
      setChanged(await setShare(folder, agent, access));
    } catch (e) {
      setErr(errorText(e));
    } finally {
      setBusy("");
    }
  };

  return (
    <div style={{ display: "grid", gap: 12 }}>
      <Err text={err || shares.err || agents.err} />
      <section className="panel form">
        <div className="card-title">
          {tr("Dossiers prêtés aux agents")}
          <Info about={tr("Dossiers prêtés aux agents")}>{tr("Un agent n'a accès qu'aux dossiers que vous lui ouvrez ici. Ses fichiers restent les vôtres : vous pouvez les lire et les modifier.")}</Info>
        </div>
        {data && !data.enabled && (
          <p className="muted small">
            {tr("Aucun dossier de partage sur ce serveur. Sur un serveur Linux, lancez une fois :")} <code>sudo ./install.sh update --share-folder {tr("VOTRE_COMPTE")}</code>
          </p>
        )}
        {data?.enabled && (
          <p className="muted small">
            {tr("Mettez un dossier dans")} <code>{data.path}</code>{tr(", puis choisissez qui y accède. Les agents le trouvent sous « @share ».")}
          </p>
        )}
        {data?.enabled && data.folders.length === 0 && <p className="muted small">{tr("Le dossier de partage est vide.")}</p>}
      </section>
      {data?.folders.map((f) => (
        <section className="panel form" key={f.name}>
          <div className="card-title">
            <code>@share/{f.name}</code>
          </div>
          <table className="tbl">
            <tbody>
              {(agents.data ?? []).map((p) => (
                <tr key={p.name}>
                  <td>{agentName(p.name, p.display_name)}</td>
                  <td>
                    <select
                      className="input narrow"
                      aria-label={tr("Accès de {0} à {1}", agentName(p.name, p.display_name), f.name)}
                      value={f.agents[p.name] ?? "none"}
                      disabled={busy !== ""}
                      onChange={(e) => void change(f.name, p.name, e.target.value as Access)}
                    >
                      <option value="none">{tr("Aucun accès")}</option>
                      <option value="ro">{tr("Lecture")}</option>
                      <option value="rw">{tr("Lecture et écriture")}</option>
                    </select>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </section>
      ))}
    </div>
  );
}
