"use client";

import { useState } from "react";
import { apiJson } from "@/lib/api";
import { tr } from "@/lib/i18n";
import { errorText } from "@/lib/rpc";
import { askConfirm } from "./Dialogs";
import { Icon } from "./Icon";
import { DiffBlock } from "./TurnSummary";

type Preview = {
  name: string;
  exists: boolean;
  files: { path: string; status: "new" | "same" | "changed" | "only_here"; diff?: string }[];
  needs: Record<"models" | "mcp_servers" | "secrets" | "folders", string[]>;
  missing: Record<"models" | "folders" | "mcp_servers", string[]>;
  available_models?: string[];
};

const STATUS: Record<Preview["files"][number]["status"], string> = { new: "nouveau", same: "identique", changed: "différent", only_here: "seulement ici" };
const NEEDS: [keyof Preview["needs"], string][] = [["models", "Modèles"], ["mcp_servers", "Serveurs MCP"], ["secrets", "Noms de secrets"], ["folders", "Dossiers de l'hôte"]];

const send = <T,>(url: string, file: File) => apiJson<T>(url, { method: "POST", headers: { "content-type": "application/x-tar" }, body: file });

/** What an agent archive holds and would change here (#175). Nothing is written until the new agent is asked for. */
export function AgentFilePreview({ onCreated }: { onCreated: (name: string, left: string[]) => void }) {
  const [preview, setPreview] = useState<Preview | null>(null);
  const [source, setSource] = useState<File | null>(null);
  const [busy, setBusy] = useState(false);
  // A missing model and the one of this server written in its place.
  const [instead, setInstead] = useState<Record<string, string>>({});
  const [err, setErr] = useState("");
  const examine = (file: File) => {
    setPreview(null);
    setInstead({});
    setErr("");
    setSource(file);
    send<Preview>("/api/agent-import/preview", file).then(setPreview, (e) => setErr(errorText(e)));
  };
  const create = (update = false) => {
    if (!source) return;
    setBusy(true);
    setErr("");
    const query = new URLSearchParams();
    if (update) query.set("update", "true");
    const chosen = Object.fromEntries(Object.entries(instead).filter(([, m]) => m));
    if (Object.keys(chosen).length) query.set("models", JSON.stringify(chosen));
    const q = query.toString();
    send<{ name: string; left: string[] }>(q ? `/api/agent-import?${q}` : "/api/agent-import", source)
      .then((r) => { setPreview(null); onCreated(r.name, r.left); }, (e) => setErr(errorText(e)))
      .finally(() => setBusy(false));
  };
  // What an update writes: the persona, the description, the test cases and the sub-agents.
  const replaced = (preview?.files ?? []).filter((f) => (f.status === "new" || f.status === "changed") && (["SOUL.md", "profile.yaml", "tests.yaml"].includes(f.path) || /^agents\/[^/]+\.md$/.test(f.path))).map((f) => f.path);
  const update = async () => {
    const help = tr("Seront écrits : {0}. Ce qui a été modifié ici dans ces fichiers est remplacé. Les droits, les skills et les images ne changent pas.", replaced.join(", "));
    if (preview && (await askConfirm({ title: tr("Mettre à jour l'agent « {0} » ?", preview.name), help, ok: tr("Mettre à jour"), danger: true }))) create(true);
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
            {preview.files.map((f) => (
              <li key={f.path}>
                <code>{f.path}</code> : {tr(STATUS[f.status])}
                {f.diff && (
                  <details>
                    <summary>{tr("Voir les différences")}</summary>
                    <DiffBlock text={f.diff} label={f.path} />
                  </details>
                )}
              </li>
            ))}
          </ul>
          {NEEDS.filter(([k]) => preview.needs[k].length).map(([k, label]) => (
            <p key={k} className="small">{tr(label)} : <span data-content>{preview.needs[k].join(", ")}</span></p>
          ))}
          {preview.missing.models.length > 0 && <p className="small err">{tr("Modèles absents de ce serveur : {0}", preview.missing.models.join(", "))}</p>}
          {preview.missing.models.map((m) => (
            <label key={m} className="small">
              {tr("À la place de « {0} »", m)}
              <select className="input narrow" value={instead[m] ?? ""} onChange={(e) => setInstead((i) => ({ ...i, [m]: e.target.value }))}>
                <option value="">{tr("Laisser tel quel")}</option>
                {(preview.available_models ?? []).map((a) => <option key={a} value={a}>{a}</option>)}
              </select>
            </label>
          ))}
          {(preview.missing.mcp_servers ?? []).length > 0 && <p className="small err">{tr("Serveurs MCP absents de ce serveur : {0}", preview.missing.mcp_servers.join(", "))}</p>}
          {preview.missing.folders.length > 0 && <p className="small err">{tr("Dossiers absents de ce serveur : {0}", preview.missing.folders.join(", "))}</p>}
          {!preview.exists && <p className="muted small">{tr("La création reprend la personnalité, la description, les tests et les sous-agents. Les droits, les skills et les images sont laissés.")}</p>}
          <div className="row-actions">
            {!preview.exists && <button type="button" className="btn primary" disabled={busy} onClick={() => create()}>{tr("Créer cet agent")}</button>}
            {preview.exists && preview.name !== "default" && replaced.length > 0 && <button type="button" className="btn primary" disabled={busy} onClick={() => void update()}>{tr("Mettre à jour cet agent")}</button>}
            <button type="button" className="btn" onClick={() => setPreview(null)}>{tr("Fermer")}</button>
          </div>
        </section>
      )}
    </>
  );
}
