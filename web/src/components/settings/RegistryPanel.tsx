"use client";

import { useEffect, useRef, useState } from "react";
import { tr } from "@/lib/i18n";
import { errorText } from "@/lib/rpc";
import { MCP_ICONS } from "@/lib/mcpIcons";
import { mcpRegistry, mcpRegistryInstall, type McpRegistryEntry } from "@/lib/settings";
import { McpIcon } from "./McpIcon";
import { Info } from "../Info";

/** Une icône de marque connue si le nom du serveur (ou son titre) est exactement celui de la marque. */
export function guessIcon(e: McpRegistryEntry): string | undefined {
  const words = `${e.registry_name.split("/").pop() ?? ""} ${e.title}`.toLowerCase().split(/[^a-z0-9]+/);
  return Object.keys(MCP_ICONS).find((k) => words.includes(k));
}

/** Les raisons données par le serveur (anglais) ; une raison inconnue s'affiche telle quelle. */
function reasonText(r: string | null): string {
  if (!r) return "";
  if (r.includes("variables")) return tr("l'adresse contient des variables à renseigner : ajoutez-le à la main.");
  if (r.includes("not a secret")) return tr("un en-tête obligatoire n'est pas un secret : ajoutez-le à la main.");
  if (r.includes("https")) return tr("le serveur distant n'est pas servi en https.");
  return r;
}

type AuthFilter = "all" | "open" | "token";

/** Recherche dans le registre officiel des serveurs MCP : serveurs distants, installables en un clic. */
export function RegistryPanel({ onInstalled, onNote, onFail }: { onInstalled: () => void; onNote: (t: string) => void; onFail: (e: unknown) => void }) {
  const [q, setQ] = useState("");
  const [auth, setAuth] = useState<AuthFilter>("all");
  const [hideInstalled, setHideInstalled] = useState(false);
  const [rows, setRows] = useState<McpRegistryEntry[]>([]);
  const [next, setNext] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [oauth, setOauth] = useState<Record<string, boolean>>({});
  const seq = useRef(0);
  const [adding, setAdding] = useState("");

  const load = (query: string, cursor: string | null) => {
    const mine = ++seq.current;
    setBusy(true);
    setError("");
    mcpRegistry(query, cursor)
      .then((r) => {
        if (mine !== seq.current) return;
        setRows((old) => (cursor ? [...old, ...r.entries.filter((x) => !old.some((o) => o.registry_name === x.registry_name))] : r.entries));
        setNext(r.next_cursor);
      })
      .catch((e) => mine === seq.current && setError(errorText(e)))
      .finally(() => mine === seq.current && setBusy(false));
  };
  // Une frappe relance la recherche au bout de 350 ms ; une réponse périmée est ignorée.
  useEffect(() => {
    const t = setTimeout(() => load(q, null), 350);
    return () => clearTimeout(t);
  }, [q]);

  const shown = rows.filter((e) => (auth === "all" || e.auth_type === auth) && !(hideInstalled && e.installed));
  const install = (e: McpRegistryEntry) => {
    setAdding(e.registry_name);
    return mcpRegistryInstall(e.registry_name, !!oauth[e.registry_name])
      .then((r) => {
        onNote(
          r.reload_error
            ? tr("{0} ajouté, mais le rechargement a échoué : {1}", e.title, r.reload_error)
            : r.needs_env.length
              ? tr("{0} ajouté (désactivé tant que {1} n'est pas défini dans le .env du serveur).", e.title, r.needs_env.join(", "))
              : r.needs_auth
                ? tr("{0} ajouté : autorisez l'accès depuis la liste ci-dessus.", e.title)
                : tr("{0} ajouté : testez-le ci-dessus.", e.title),
        );
        setRows((old) => old.map((o) => (o.registry_name === e.registry_name ? { ...o, installed: true } : o)));
        onInstalled();
      })
      .catch(onFail)
      .finally(() => setAdding(""));
  };

  return (
    <div className="stack">
      <p className="muted small">{tr("Serveurs de tiers, non vérifiés.")} <Info about={tr("Serveurs de tiers, non vérifiés.")}>{tr("Registre officiel des serveurs MCP. Ces serveurs sont publiés par des tiers et ne sont pas vérifiés : ne connectez que ceux en qui vous avez confiance. Seuls les serveurs distants (https) sont proposés.")}</Info></p>
      <div className="mcp-filters">
        <input className="input" type="search" value={q} onChange={(e) => setQ(e.target.value)} placeholder={tr("Rechercher dans le registre (nom, description…)")} aria-label={tr("Rechercher dans le registre")} />
        <select className="input" value={auth} onChange={(e) => setAuth(e.target.value as AuthFilter)} aria-label={tr("Authentification")}>
          <option value="all">{tr("Toute authentification")}</option>
          <option value="open">{tr("Sans clé requise")}</option>
          <option value="token">{tr("Jeton requis")}</option>
        </select>
        <label className="check"><input type="checkbox" checked={hideInstalled} onChange={(e) => setHideInstalled(e.target.checked)} /> {tr("Masquer les installés")}</label>
      </div>
      {error && <p className="error small" role="alert">{error}</p>}
      <ul className="mcp-grid">
        {shown.map((e) => (
          <li key={e.registry_name} className="mcp-card">
            <McpIcon icon={guessIcon(e)} name={e.title} />
            <div className="mcp-card-main">
              <b>{e.title}</b>
              <span className="muted small">{e.description}</span>
              <span className="muted small">
                {e.host}
                {e.version ? ` · v${e.version}` : ""}
                {e.auth_type === "token" ? ` · ${tr("Jeton requis : {0}", e.required_env.join(", "))}` : ""}
                {e.website_url && <> · <a href={e.website_url} target="_blank" rel="noopener noreferrer">{tr("Documentation")}</a></>}
              </span>
              {!e.installable && <span className="muted small">{tr("Non installable ici : {0}", reasonText(e.reason))}</span>}
              {e.installable && !e.installed && e.auth_type === "open" && (
                <label className="check small"><input type="checkbox" checked={!!oauth[e.registry_name]} onChange={(x) => setOauth({ ...oauth, [e.registry_name]: x.target.checked })} /> {tr("Ce serveur demande une autorisation (OAuth)")}</label>
              )}
            </div>
            {e.installed ? (
              <span className="pill scheduled">{tr("Installé")}</span>
            ) : (
              <button className="btn" disabled={!e.installable || !!adding} onClick={() => void install(e)} aria-label={tr("Ajouter {0}", e.title)}>{adding === e.registry_name ? tr("Ajout…") : tr("Ajouter")}</button>
            )}
          </li>
        ))}
      </ul>
      {!busy && !error && !shown.length && <p className="muted small">{tr("Aucun serveur ne correspond.")}</p>}
      {busy && <p className="muted small" role="status">{tr("Recherche…")}</p>}
      {next && !busy && <button className="btn" onClick={() => load(q, next)}>{tr("Charger plus")}</button>}
    </div>
  );
}
