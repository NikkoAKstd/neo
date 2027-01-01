"use client";

import { useState } from "react";
import { apiJson } from "@/lib/api";
import { tr } from "@/lib/i18n";
import { errorText } from "@/lib/rpc";
import { Icon } from "./Icon";

type Preview = {
  name: string;
  exists: boolean;
  files: { path: string; status: "new" | "same" | "changed" | "only_here" }[];
  needs: Record<"models" | "mcp_servers" | "secrets" | "folders", string[]>;
  missing: Record<"models" | "folders", string[]>;
};

const STATUS: Record<Preview["files"][number]["status"], string> = { new: "nouveau", same: "identique", changed: "différent", only_here: "seulement ici" };
const NEEDS: [keyof Preview["needs"], string][] = [["models", "Modèles"], ["mcp_servers", "Serveurs MCP"], ["secrets", "Noms de secrets"], ["folders", "Dossiers de l'hôte"]];

/** What an agent archive holds and would change here (#175). Nothing is written. */
export function AgentFilePreview() {
  const [preview, setPreview] = useState<Preview | null>(null);
  const [err, setErr] = useState("");
  const examine = (file: File) => {
    setPreview(null);
    setErr("");
    apiJson<Preview>("/api/agent-import/preview", { method: "POST", headers: { "content-type": "application/x-tar" }, body: file }).then(setPreview, (e) => setErr(errorText(e)));
  };
  return (
    <>
      <label className="btn" data-free>
        <Icon name="upload" size={14} /> {tr("Examiner un fichier…")}
        <input
          type="file"
          accept=".tar"
          className="sr-only"
          onChange={(e) => {
            const file = e.target.files?.[0];
            e.target.value = "";
            if (file) examine(file);
          }}
        />
      </label>
      {err && <span className="err" role="alert">{err}</span>}
      {preview && (
        <section className="panel form agent-preview" aria-label={tr("Contenu du fichier")}>
          <div className="card-title">{preview.exists ? tr("L'agent « {0} » existe déjà ici", preview.name) : tr("L'agent « {0} » n'existe pas ici", preview.name)}</div>
          <p className="muted small">{tr("Rien n'a été écrit.")}</p>
          <ul className="small" data-content>
            {preview.files.map((f) => <li key={f.path}><code>{f.path}</code> : {tr(STATUS[f.status])}</li>)}
          </ul>
          {NEEDS.filter(([k]) => preview.needs[k].length).map(([k, label]) => (
            <p key={k} className="small">{tr(label)} : <span data-content>{preview.needs[k].join(", ")}</span></p>
          ))}
          {preview.missing.models.length > 0 && <p className="small err">{tr("Modèles absents de ce serveur : {0}", preview.missing.models.join(", "))}</p>}
          {preview.missing.folders.length > 0 && <p className="small err">{tr("Dossiers absents de ce serveur : {0}", preview.missing.folders.join(", "))}</p>}
          <div><button type="button" className="btn" onClick={() => setPreview(null)}>{tr("Fermer")}</button></div>
        </section>
      )}
    </>
  );
}
