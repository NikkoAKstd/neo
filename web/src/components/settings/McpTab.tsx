"use client";

import { askConfirm } from "../Dialogs";
import { agentName } from "@/lib/agentName";
import { tr } from "@/lib/i18n";
import { Menu } from "../Menu";
import { useEffect, useRef, useState } from "react";
import { ThemePanel } from "./ConfigPanel";
import { Err, Note, Switch, useLoad } from "./common";
import { McpIcon } from "./McpIcon";
import { RegistryPanel } from "./RegistryPanel";
import { leftOutText } from "@/lib/mcpOffer";
import { mcpAuthCancel, mcpAuthFlow, mcpAuthSignOut, mcpAuthStart, mcpCatalog, mcpOAuthSettings, mcpSetOAuthBase, mcpOAuthClient, mcpSetOAuthClient, setEnv as storeSecret, type McpOAuthClient, mcpInstall, npmMcpInstall, npmMcpLatest, npmMcpUpdate, type McpCatalogEntry, mcpAdd, mcpEnable, mcpRemove, mcpServers, mcpSetApproval, mcpSetExclude, mcpTest, mcpTools, type McpGrants, type McpNew, type McpToolCatalog } from "@/lib/settings";
import { errorText } from "@/lib/rpc";
import { secretVarFor } from "@/lib/mcpSecret";
import { Info } from "../Info";

/** Ajoute un serveur du catalogue en mode local (`npx` épinglé, lancé par le démon MCP), puis le teste pour dire l'échec en clair. */
async function installLocal(e: McpCatalogEntry): Promise<void> {
  await mcpInstall(e.name, true);
  const t = await mcpTest(e.name).catch((x: unknown) => ({ ok: false as const, tools: [], error: errorText(x) }));
  if (!t.ok) {
    throw new Error(
      tr("{0} (local) est déclaré mais ne démarre pas : {1}. Le démon MCP lance le paquet épinglé par npx : il lui faut Node.js 18.14 ou plus (avec npx) et l'accès au registre npm. Sinon, supprimez ce serveur et ajoutez-le en mode « Distant (https) » s'il existe.", e.title, t.error),
    );
  }
}

/** Mise à jour d'un serveur MCP lancé par npx épinglé : l'administrateur choisit quand, sans attendre une version de Neo. */
function NpmUpdate({ name, onDone, onNote, onFail }: { name: string; onDone: () => void; onNote: (t: string) => void; onFail: (e: unknown) => void }) {
  const [busy, setBusy] = useState(false);
  return (
    <button
      className="btn"
      disabled={busy}
      onClick={async () => {
        setBusy(true);
        try {
          const l = await npmMcpLatest(name);
          if (!l.update_available) {
            onNote(tr("{0} est à jour (version {1}).", name, l.latest));
          } else if (await askConfirm({ title: tr("Mettre à jour {0} ?", name), help: tr("De la version {0} à la version {1} ; le démon MCP télécharge le paquet npm au prochain démarrage.", l.current ?? "?", l.latest), ok: tr("Mettre à jour") })) {
            const r = await npmMcpUpdate(name, l.latest);
            onNote(r.reload_error ? tr("Version {0} déclarée, mais le rechargement a échoué : {1}", r.to, r.reload_error) : tr("{0} : version {1} (avant : {2}). Elle prend effet pour les nouvelles conversations ; testez-la.", name, r.to, r.from));
            onDone();
          }
        } catch (e) {
          onFail(e);
        } finally {
          setBusy(false);
        }
      }}
    >
      {tr("Mettre à jour")}
    </button>
  );
}

export function McpTab() {
  const list = useLoad(mcpServers);
  const cat = useLoad(mcpTools);
  const catalog = useLoad(mcpCatalog);
  const iconOf = (name: string) => catalog.data?.find((e) => e.name === name)?.icon;
  const [note, setNote] = useState("");
  const [result, setResult] = useState<Record<string, string>>({});
  const [err, setErr] = useState("");
  const [testing, setTesting] = useState<string[]>([]);
  return (
    <div className="stack-lg">
      <Err text={err || list.err} />
      <Note text={note} />
      {(list.data ?? []).some((s) => s.auth === "oauth") && <OAuthSettings />}
      <section className="panel form">
        <div className="card-title">{tr("Serveurs MCP")} <Info about={tr("Serveurs MCP")}>{tr("Réservé aux administrateurs ; chaque ajout ou suppression est consigné au journal d'audit et prend effet pour les nouvelles conversations. Les secrets s'écrivent ${NOM} : la valeur reste dans le fichier .env du serveur.")}</Info></div>
        <ul className="rows">
          {(list.data ?? []).map((s) => (
            <li key={s.name} className="top">
              <div className="row-main static">
                <span>
                  <McpIcon icon={iconOf(s.name)} name={s.name} size={22} /> <b>{s.name}</b> <span className="pill">{s.transport}</span>{" "}
                  <span className={`pill ${s.connected ? "scheduled" : s.health === "failed" ? "paused" : ""}`}>{s.connected ? tr("connecté") : s.health}</span>
                  {s.needs_auth && <span className="pill paused">{tr("autorisation requise")}</span>}
                </span>
                <span className="muted small">{s.url ?? s.command}</span>
                {s.last_error && <span className="error small">{s.last_error}</span>}
                {s.enabled && leftOutText(s.left_out) && <span className="error small" role="status">{leftOutText(s.left_out)}</span>}
                {s.enabled && s.on_demand && <span className="muted small">{tr("Outils chargés à la demande")} <Info about={tr("Outils chargés à la demande")}>{tr("Trop volumineux pour être envoyés d'emblée : ses outils sont chargés à la demande par l'agent.")}</Info></span>}
                {result[s.name] && <span className="small" style={{ whiteSpace: "pre-wrap" }}>{result[s.name]}</span>}
              </div>
              <div className="row-ctl">
              {s.accounts === "personal" && <span className="pill scheduled">{tr("comptes personnels")}</span>}
              {s.auth === "oauth" && s.accounts !== "personal" && (
                <OAuthButton
                  shared={s.accounts === "shared"}
                  server={s.name}
                  signedIn={!s.needs_auth}
                  onDone={() => {
                    list.reload();
                    cat.reload();
                  }}
                  onFail={(e) => setErr(/redirect_base/.test(errorText(e)) ? tr("Renseignez d'abord l'« Adresse de retour OAuth », juste en dessous.") : errorText(e))}
                />
              )}
              {s.command?.endsWith("npx") && (
                <NpmUpdate name={s.name} onDone={() => { list.reload(); cat.reload(); }} onNote={(t) => setResult((r) => ({ ...r, [s.name]: t }))} onFail={(e) => setErr(errorText(e))} />
              )}
              <button
                className="btn"
                disabled={testing.includes(s.name)}
                onClick={() => {
                  setTesting((t) => [...t, s.name]);
                  void mcpTest(s.name)
                    .then((r) => {
                  setResult((old) => ({ ...old, [s.name]: r.ok ? tr("OK : {0} outil(s) — {1}", r.tools.length, r.tools.map((t) => t.name).join(", ")) : tr("Échec : {0}", r.error) }));
                  cat.reload();
                })
                    .catch((e) => setErr(errorText(e)))
                    .finally(() => setTesting((t) => t.filter((n) => n !== s.name)));
                }}
              >
                {testing.includes(s.name) ? tr("Test en cours…") : tr("Tester")}
              </button>
              <Menu
                label={tr("Actions du serveur {0}", s.name)}
                items={[{ label: tr("Supprimer"), icon: "trash", danger: true, onSelect: () => void askConfirm({ title: tr("Supprimer le serveur MCP {0} ?", s.name), help: tr("Les agents perdent ses outils dès les prochaines conversations."), ok: tr("Supprimer"), danger: true }).then((ok) => void (ok && mcpRemove(s.name).then(list.reload).catch((e) => setErr(errorText(e))))) }]}
              />
              <Switch on={s.enabled} label={tr("Activer {0}", s.name)} onChange={(v) => void mcpEnable(s.name, v).then(list.reload).catch((e) => setErr(errorText(e)))} />
              </div>
              {s.auth === "oauth" && <OAuthClientEditor server={s.name} onSaved={list.reload} />}
              <ServerTools server={s.name} grants={s.grants} cat={cat.data} onChange={() => { cat.reload(); list.reload(); }} onFail={(e) => setErr(errorText(e))} />
              {s.grants && <Grants g={s.grants} />}
            </li>
          ))}
          {list.data?.length === 0 && <li className="muted pad">{tr("Aucun serveur MCP déclaré.")}</li>}
        </ul>
      </section>
      <Catalog
        entries={catalog.data ?? []}
        onNote={setNote}
        onFail={(x) => setErr(errorText(x))}
        onRegistry={list.reload}
        onInstall={(e, local) =>
          (local
            ? installLocal(e).then(() => ({ ok: true, reload_error: null as string | null, needs_auth: false, needs_env: [] as string[] }))
            : mcpInstall(e.name)
          )
            .then((r) => {
              setErr("");
              setNote(
                r.reload_error
                  ? tr("{0} ajouté, mais le rechargement a échoué : {1}", e.title, r.reload_error)
                  : r.needs_env?.length
                    ? tr("{0} ajouté (désactivé tant que {1} n'est pas défini dans le .env du serveur).", e.title, r.needs_env.join(", "))
                    : r.needs_auth
                      ? tr("{0} ajouté : autorisez l'accès depuis la liste ci-dessus.", e.title)
                      : tr("{0} ajouté : testez-le ci-dessus.", e.title),
              );
              list.reload();
              catalog.reload();
            })
            .catch((x) => setErr(errorText(x)))
        }
      />
      <AddNpmServer onDone={() => { list.reload(); cat.reload(); }} onFail={(e) => setErr(errorText(e))} />
      <AddServer onDone={list.reload} onFail={(e) => setErr(errorText(e))} />
      <ThemePanel id="mcp" />
    </div>
  );
}

const CATEGORIES: Array<[string, string]> = [
  ["communication", "Communication"],
  ["productivite", "Productivité"],
  ["gestion", "Gestion de projet"],
  ["developpement", "Développement"],
  ["design", "Design"],
  ["finance", "Finance"],
];

/** Le catalogue : des connecteurs connus, ajoutés en un clic (mêmes contrôles qu'un ajout manuel). */
function Catalog({ entries, onInstall, onRegistry, onNote, onFail }: { entries: McpCatalogEntry[]; onInstall: (e: McpCatalogEntry, local: boolean) => Promise<unknown>; onRegistry: () => void; onNote: (t: string) => void; onFail: (e: unknown) => void }) {
  const [src, setSrc] = useState<"curated" | "registry">("curated");
  const [q, setQ] = useState("");
  const [adding, setAdding] = useState("");
  // Les serveurs qui existent en deux modes (distant ou local) : le choix de l'utilisateur, distant par défaut.
  const [modes, setModes] = useState<Record<string, "remote" | "local">>({});
  const needle = q.trim().toLowerCase();
  const shown = entries.filter((e) => !needle || `${e.title} ${e.name} ${tr(e.description)}`.toLowerCase().includes(needle));
  if (!entries.length) return null;
  return (
    <section className="panel form">
      <div className="card-title">{tr("Catalogue de connecteurs")}</div>
      <div className="seg mcp-src" role="tablist" aria-label={tr("Source du catalogue")}>
        <button type="button" role="tab" aria-selected={src === "curated"} className={src === "curated" ? "on" : ""} onClick={() => setSrc("curated")}>{tr("Recommandés")}</button>
        <button type="button" role="tab" aria-selected={src === "registry"} className={src === "registry" ? "on" : ""} onClick={() => setSrc("registry")}>{tr("Registre officiel")}</button>
      </div>
      {src === "registry" && <RegistryPanel onInstalled={onRegistry} onNote={onNote} onFail={onFail} />}
      {src === "curated" && <input className="input" type="search" value={q} onChange={(e) => setQ(e.target.value)} placeholder={tr("Rechercher (Gmail, Notion, GitHub…)")} aria-label={tr("Rechercher un connecteur")} />}
      {src === "curated" && CATEGORIES.map(([cat, label]) => {
        const rows = shown.filter((e) => e.category === cat);
        if (!rows.length) return null;
        return (
          <div key={cat}>
            <div className="muted small mcp-cat">{tr(label)}</div>
            <ul className="mcp-grid">
              {rows.map((e) => (
                <li key={e.name} className="mcp-card">
                  <McpIcon icon={e.icon} name={e.title} />
                  <div className="mcp-card-main">
                    <b>{tr(e.title)}</b>
                    <span className="muted small clamp">{tr(e.description)}</span>
                    {e.local && <span className="muted small">{modes[e.name] === "local" ? tr("Tourne sur votre serveur") : tr("Vos données partent chez l'éditeur")} <Info about={e.title}>{modes[e.name] === "local" ? tr("Local : le démon MCP de votre serveur télécharge et lance le paquet npm (Node.js 18.14 ou plus), sans rien régler ; vos données restent chez vous. Mise à jour en un clic.") : tr("Distant : serveur hébergé par l'éditeur, sans installation ; vos données lui sont envoyées.")}</Info></span>}
                    {e.local && !e.installed && (
                      <select className="input" value={modes[e.name] ?? "remote"} onChange={(ev) => setModes({ ...modes, [e.name]: ev.target.value as "remote" | "local" })} aria-label={tr("Mode de {0}", e.title)}>
                        <option value="remote">{tr("Distant (https)")}</option>
                        <option value="local">{tr("Local (npm)")}</option>
                      </select>
                    )}
                    <span className="muted small">{e.auth_type === "oauth" ? tr("Connexion OAuth") : e.auth_type === "token" ? tr("Jeton requis : {0}", e.required_env.join(", ")) : tr("Sans authentification")}</span>
                  </div>
                  {e.installed ? (
                    <span className="pill scheduled">{tr("Installé")}</span>
                  ) : (
                    <button
                      className="btn"
                      disabled={!!adding}
                      onClick={() => {
                        setAdding(e.name);
                        void onInstall(e, e.local === true && modes[e.name] === "local").finally(() => setAdding(""));
                      }}
                      aria-label={tr("Ajouter {0}", e.title)}
                    >
                      {adding === e.name ? tr("Ajout…") : tr("Ajouter")}
                    </button>
                  )}
                </li>
              ))}
            </ul>
          </div>
        );
      })}
      {src === "curated" && !shown.length && <p className="muted small">{tr("Aucun connecteur ne correspond.")}</p>}
    </section>
  );
}

/** Les outils d'un serveur, un interrupteur chacun : un outil éteint n'est proposé à aucun agent. */
function ServerTools({ server, grants, cat, onChange, onFail }: { server: string; grants?: McpGrants; cat: McpToolCatalog | null; onChange: () => void; onFail: (e: unknown) => void }) {
  const row = cat?.servers.find((x) => x.name === server);
  // La liste part entière à chaque clic : on la bâtit sur ce qui vient d'être demandé, pas sur le dernier état lu, et les
  // envois se suivent. Sans cela, décocher deux outils de suite rallumait le premier.
  const [asked, setAsked] = useState<string[] | null>(null);
  const latest = useRef<string[] | null>(null);
  const chain = useRef<Promise<unknown>>(Promise.resolve());
  const [saving, setSaving] = useState("");
  if (!row) return null;
  const [ask, allow] = [row.ask ?? [], row.allow ?? []];
  const setRule = async (name: string, rule: string) => {
    const others = (l: string[]) => l.filter((x) => x !== name);
    setSaving(name);
    try {
      await mcpSetApproval(server, rule === "ask" ? [...others(ask), name] : others(ask), rule === "allow" ? [...others(allow), name] : others(allow));
    } catch (e) {
      onFail(e);
    }
    onChange();
    setSaving("");
  };
  if (!row.tools.length)
    return <p className="muted small tool-pick">{tr("« Tester » liste ses outils.")}</p>;
  const isOn = (t: { name: string; enabled: boolean }) => (asked ? (asked.includes(t.name) ? false : t.enabled || row.exclude.includes(t.name)) : t.enabled);
  const off = row.tools.filter((t) => !isOn(t)).length;
  const toggle = (name: string, on: boolean) => {
    const base = latest.current ?? row.exclude;
    const exclude = on ? base.filter((x) => x !== name) : [...base.filter((x) => x !== name), name];
    latest.current = exclude;
    setAsked(exclude);
    chain.current = chain.current.then(async () => {
      if (latest.current !== exclude) return; // un clic plus récent emporte celui-ci
      try {
        await mcpSetExclude(server, exclude);
      } catch (e) {
        if (latest.current === exclude) {
          latest.current = null;
          setAsked(null);
        }
        onFail(e);
      }
      onChange();
    });
  };
  return (
    <details className="tool-pick">
      <summary>{tr("Outils ({0} sur {1} activés)", row.tools.length - off, row.tools.length)}</summary>
      <ul className="tool-list">
        {row.tools.map((t) => (
          <li key={t.name}>
            <label className="check" title={t.description}>
              <input type="checkbox" checked={isOn(t)} onChange={(e) => toggle(t.name, e.target.checked)} /> <code>{t.name}</code>
            </label>
            {grants && grants.source !== "plugin" && isOn(t) && (
              <select className="input tool-rule" disabled={!!saving} value={ask.includes(t.name) ? "ask" : allow.includes(t.name) ? "allow" : ""} onChange={(e) => void setRule(t.name, e.target.value)} aria-label={tr("Approbation de {0}", t.name)}>
                <option value="">{grants.approval === "ask" ? tr("Demander (règle du serveur)") : tr("Sans demander (règle du serveur)")}</option>
                <option value="ask">{tr("Demander à chaque appel")}</option>
                <option value="allow">{tr("Ne jamais demander")}</option>
              </select>
            )}
            {t.description && <span className="muted small">{t.description.split("\n")[0]?.slice(0, 120)}</span>}
          </li>
        ))}
      </ul>
      {row.include.length > 0 && <p className="muted small">{tr("Limité à la liste « include » de config.yaml.")}</p>}
    </details>
  );
}

/** Les droits effectifs d'un serveur, chacun avec la clé de configuration qui en décide. */
const isolationText = (level: McpGrants["isolation"]) =>
  level === "full" ? tr("séparé des autres serveurs")
    : level === "partial" ? tr("fichiers et secrets séparés, mais un autre serveur peut l'arrêter")
      : level === "shared" ? tr("aucune : un autre serveur peut lire ses fichiers et ses secrets")
        : tr("mesurée au premier lancement");

const filesText = (g: McpGrants) => [
  tr("son propre dossier"),
  g.files_read ? (g.files_read.length ? tr("lit {0}", g.files_read.join(", ")) : tr("lit le système seulement")) : tr("lit ce que le service peut lire"),
  ...(g.files_write?.length ? [tr("écrit dans {0}", g.files_write.join(", "))] : []),
].join(" · ");

function Grants({ g }: { g: McpGrants }) {
  const local = g.runs === "local";
  const limits = [tr("{0} s par appel", g.limits.timeout_s), tr("{0} Ko de réponse", Math.round(g.limits.output_bytes / 1024)), ...(g.limits.memory_mb ? [tr("{0} Mo de mémoire", g.limits.memory_mb)] : [])];
  const extra = [...(g.elicitation ? [tr("poser des questions")] : []), ...(g.sampling ? [tr("appeler le modèle")] : [])];
  const rows: Array<[string, string, string]> = [
    [tr("Déclaré par"), g.source === "plugin" ? tr("un plugin") : "config.yaml", ""],
    [tr("S'exécute"), local ? tr("sur votre serveur") : tr("chez son éditeur"), local ? "command" : "url"],
    ...(local ? [
      [tr("Fichiers"), filesText(g), "files"],
      [tr("Réseau"), g.network ? tr("Internet, selon le pare-feu du service") : tr("aucun"), "network"],
      [tr("Isolation"), isolationText(g.isolation), "mcp.require_isolation"],
    ] as Array<[string, string, string]> : []),
    [tr("Approbation"), g.approval === "ask" ? tr("une carte par appel") : tr("aucune carte"), "require_approval"],
    [tr("Secrets reçus"), g.credentials.join(", ") || (g.oauth ? tr("un jeton OAuth") : tr("aucun")), local ? "env" : g.oauth ? "auth" : "headers"],
    ...(extra.length ? [[tr("Peut aussi"), extra.join(", "), "elicitation, sampling"] as [string, string, string]] : []),
    [tr("Limites"), limits.join(" · "), "timeout_s, mcp.*"],
    ...g.limited_agents.map((a): [string, string, string] => [tr("Agent {0}", agentName(a.agent)), a.tools.length ? tr("seulement {0}", a.tools.join(", ")) : tr("aucun outil"), "mcp.agent_tools"]),
  ];
  return (
    <details className="tool-pick">
      <summary>{tr("Droits effectifs")}</summary>
      <dl className="mcp-grants">
        {rows.map(([what, value, key]) => (
          <div key={what}>
            <dt className="muted small">{what}</dt>
            <dd className="small">{value} {key && <code className="muted">{key}</code>}</dd>
          </div>
        ))}
      </dl>
      <p className="muted small">{tr("Un droit retiré vaut aussitôt, même dans une conversation déjà ouverte.")}</p>
    </details>
  );
}

const lines = (t: string) => t.split("\n").map((l) => l.trim()).filter(Boolean);
const pairs = (t: string, sep: string) => Object.fromEntries(lines(t).map((l) => { const i = l.indexOf(sep); return i < 0 ? [l, ""] : [l.slice(0, i).trim(), l.slice(i + 1).trim()]; }));

/** « Ajouter un serveur npm » : un paquet MCP publié sur npm, lancé par le démon MCP (`npx -y paquet@x.y.z`), sans rien régler sur la machine. */
function AddNpmServer({ onDone, onFail }: { onDone: () => void; onFail: (e: unknown) => void }) {
  const [name, setName] = useState("");
  const [pkg, setPkg] = useState("");
  const [version, setVersion] = useState("");
  const [exclude, setExclude] = useState("");
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState("");
  return (
    <section className="panel form">
      <div className="card-title">{tr("Ajouter un serveur npm")} <Info about={tr("Ajouter un serveur npm")}>{tr("Un serveur MCP publié sur npm (par exemple @upstash/context7-mcp), lancé par le démon MCP avec npx et une version précise. Le paquet rejoint la liste des paquets autorisés (mcp.npm_packages) ; l'approbation des appels reste requise. Node.js 18.14 ou plus est nécessaire sur la machine du démon.")}</Info></div>
      <label className="field">{tr("Nom")}<input className="input" value={name} onChange={(e) => setName(e.target.value)} placeholder="context7" aria-label={tr("Nom du serveur")} /></label>
      <label className="field">{tr("Paquet npm")}<input className="input" value={pkg} onChange={(e) => setPkg(e.target.value)} placeholder="@upstash/context7-mcp" aria-label={tr("Paquet npm")} /></label>
      <label className="field">{tr("Version (facultatif : la dernière)")}<input className="input" value={version} onChange={(e) => setVersion(e.target.value)} placeholder="1.2.3" aria-label={tr("Version")} /></label>
      <label className="field">{tr("Outils à ne pas exposer (séparés par des virgules)")}<input className="input" value={exclude} onChange={(e) => setExclude(e.target.value)} aria-label={tr("Outils exclus")} /></label>
      {note && <p className="muted small" role="status">{note}</p>}
      <div className="row-actions">
        <button
          className="btn primary"
          disabled={busy || !name.trim() || !pkg.trim()}
          onClick={async () => {
            setBusy(true);
            setNote("");
            try {
              await npmMcpInstall({ name: name.trim(), package: pkg.trim(), version: version.trim() || undefined, exclude: exclude.split(",").map((t) => t.trim()).filter(Boolean) });
              const t = await mcpTest(name.trim()).catch((x: unknown) => ({ ok: false as const, tools: [], error: errorText(x) }));
              setNote(t.ok ? tr("{0} ajouté : {1} outil(s) disponible(s).", name.trim(), t.tools.length) : tr("{0} ajouté mais il ne démarre pas : {1}. Il lui faut Node.js 18.14 ou plus (avec npx) et l'accès au registre npm sur la machine du démon MCP.", name.trim(), t.error));
              setName("");
              setPkg("");
              setVersion("");
              setExclude("");
              onDone();
            } catch (e) {
              onFail(e);
            } finally {
              setBusy(false);
            }
          }}
        >
          {tr("Ajouter")}
        </button>
      </div>
    </section>
  );
}

function AddServer({ onDone, onFail }: { onDone: () => void; onFail: (e: unknown) => void }) {
  const [kind, setKind] = useState<"url" | "command">("url");
  const [name, setName] = useState("");
  const [url, setUrl] = useState("https://");
  const [headers, setHeaders] = useState("");
  const [command, setCommand] = useState("");
  const [args, setArgs] = useState("");
  const [env, setEnv] = useState("");
  const [ok, setOk] = useState(false);
  const [msg, setMsg] = useState("");
  const submit = () => {
    const m: McpNew = { name: name.trim() };
    if (kind === "url") {
      m.url = url.trim();
      if (headers.trim()) m.headers = pairs(headers, ":");
    } else {
      m.command = command.trim();
      if (args.trim()) m.args = lines(args);
      if (env.trim()) m.env = pairs(env, "=");
      m.confirm_command = ok;
    }
    mcpAdd(m)
      .then((r) => {
        setMsg(r.reload_error ? tr("Ajouté, mais le rechargement a échoué : {0}", r.reload_error) : tr("Serveur ajouté : testez-le ci-dessus."));
        setName("");
        setUrl("https://");
        setHeaders("");
        setCommand("");
        setArgs("");
        setEnv("");
        setOk(false);
        onDone();
      })
      .catch((e) => { setMsg(""); onFail(e); });
  };
  return (
    <section className="panel form">
      <div className="card-title">{tr("Ajouter un serveur MCP")} <Info about={tr("Ajouter un serveur MCP")}>{tr("npx, uvx et les lanceurs similaires sont refusés tant que « Autoriser npx, uvx… » n'est pas activé dans les limites ci-dessous.")}</Info></div>
      <form className="form mcp-add" onSubmit={(e) => { e.preventDefault(); submit(); }}>
        <label className="field">{tr("Nom (a-z, 0-9, - et _)")}<input className="input" value={name} onChange={(e) => setName(e.target.value)} placeholder="github" required /></label>
        <div className="seg" role="tablist">
          <button type="button" role="tab" aria-selected={kind === "url"} className={kind === "url" ? "on" : ""} onClick={() => setKind("url")}>{tr("Serveur distant (https)")}</button>
          <button type="button" role="tab" aria-selected={kind === "command"} className={kind === "command" ? "on" : ""} onClick={() => setKind("command")}>{tr("Programme local")}</button>
        </div>
        {kind === "url" ? (
          <>
            <label className="field">{tr("Adresse")}<input className="input" value={url} onChange={(e) => setUrl(e.target.value)} placeholder="https://mcp.exemple.com/mcp" /></label>
            <label className="field">{tr("En-têtes (un par ligne, Nom: valeur)")}<textarea className="input mono" rows={2} value={headers} onChange={(e) => setHeaders(e.target.value)} placeholder="Authorization: Bearer ${GITHUB_TOKEN}" /></label>
          </>
        ) : (
          <>
            <label className="field">{tr("Commande (chemin absolu)")}<input className="input mono" value={command} onChange={(e) => setCommand(e.target.value)} placeholder="/usr/local/bin/mon-serveur-mcp" /></label>
            <label className="field">{tr("Arguments (un par ligne)")}<textarea className="input mono" rows={2} value={args} onChange={(e) => setArgs(e.target.value)} /></label>
            <label className="field">{tr("Variables d'environnement (un NOM=${SECRET} par ligne)")}<textarea className="input mono" rows={2} value={env} onChange={(e) => setEnv(e.target.value)} placeholder="API_KEY=${MA_CLE}" /></label>
            <label className="check"><input type="checkbox" checked={ok} onChange={(e) => setOk(e.target.checked)} /> {tr("Je confirme : ce programme sera lancé sur le serveur, avec ses droits.")}</label>
            </>
        )}
        <button className="btn primary" disabled={!name.trim() || (kind === "command" && !ok)}>{tr("Ajouter")}</button>
        {msg && <p className="muted small" role="status">{msg}</p>}
      </form>
    </section>
  );
}

/**
 * Le bouton d'autorisation d'un serveur `auth: oauth` : ouvre la page du fournisseur (onglet à part), suit le flux
 * (`/api/mcp/oauth/flows/{id}`) jusqu'au retour du navigateur, puis recharge la liste. Connecté : « Déconnecter ».
 */
function OAuthButton({ shared, server, signedIn, onDone, onFail }: { shared?: boolean; server: string; signedIn: boolean; onDone: () => void; onFail: (e: unknown) => void }) {
  const [state, setState] = useState<"idle" | "starting" | "waiting" | "exchanging">("idle");
  const [url, setUrl] = useState("");
  const [msg, setMsg] = useState("");
  const flow = useRef<string | null>(null);
  const timer = useRef<ReturnType<typeof setInterval> | null>(null);
  const stop = () => {
    if (timer.current) clearInterval(timer.current);
    timer.current = null;
  };
  useEffect(() => () => stop(), []);

  const poll = (id: string) => {
    stop();
    timer.current = setInterval(() => {
      mcpAuthFlow(id)
        .then((f) => {
          if (f.status === "exchanging") setState("exchanging");
          if (f.status === "approved") {
            stop();
            setState("idle");
            setUrl("");
            setMsg(tr("Autorisation accordée."));
            onDone();
          } else if (f.status === "error") {
            stop();
            setState("idle");
            setUrl("");
            setMsg(tr("Autorisation refusée : {0}", f.error ?? ""));
          }
        })
        .catch(() => {
          // Flux expiré ou oublié : on arrête de le suivre, la liste dit où en est le serveur.
          stop();
          setState("idle");
          setUrl("");
          onDone();
        });
    }, 1500);
  };

  const start = () => {
    setMsg("");
    setState("starting");
    // Un onglet ouvert pendant le clic n'est pas bloqué sur téléphone ; on y charge l'adresse à son retour.
    const tab = window.open("", "_blank");
    mcpAuthStart(server)
      .then((r) => {
        if (r.status === "approved" || !r.flow_id || !r.auth_url) {
          // Sans navigateur (client_credentials) : le jeton est déjà là.
          tab?.close();
          setState("idle");
          setMsg(tr("Autorisation accordée."));
          onDone();
          return;
        }
        flow.current = r.flow_id;
        setUrl(r.auth_url);
        setState("waiting");
        if (tab) {
          tab.opener = null;
          tab.location.href = r.auth_url;
        }
        poll(r.flow_id);
      })
      .catch((e) => {
        tab?.close();
        setState("idle");
        onFail(e);
      });
  };
  const cancel = () => {
    stop();
    if (flow.current) void mcpAuthCancel(flow.current).catch(() => undefined);
    setState("idle");
    setUrl("");
  };
  const out = async () => {
    if (!(await askConfirm({ title: tr("Déconnecter {0} ?", server), help: tr("Les jetons sont révoqués puis effacés."), ok: tr("Déconnecter"), danger: true }))) return;
    mcpAuthSignOut(server).then(onDone).catch(onFail);
  };

  if (state === "idle")
    return (
      <>
        {signedIn ? (
          <button type="button" className="btn" onClick={() => void out()}>
            {tr("Déconnecter")}
          </button>
        ) : (
          <button
            type="button"
            className="btn primary"
            onClick={() => {
              // Ouverture dans le même geste : la confirmation rend la main avant `start`, qui ouvre la fenêtre.
              if (!shared) return start();
              void askConfirm({ title: tr("Autoriser un compte partagé pour {0} ?", server), help: tr("Tous ceux dont l'agent peut se servir de ce serveur agiront avec ce compte, sous son nom. Pour que chacun utilise le sien, mettez « accounts: personal » sur ce serveur dans config.yaml."), ok: tr("Autoriser") }).then((ok) => void (ok && start()));
            }}
          >
            {tr("Autoriser")}
          </button>
        )}
        {msg && (
          <span className="small muted" role="status">
            {msg}
          </span>
        )}
      </>
    );
  return (
    <span className="oauth-wait" role="status">
      <span className="small muted">{state === "starting" ? tr("Préparation…") : state === "exchanging" ? tr("Finalisation…") : tr("En attente de l'autorisation dans l'onglet ouvert…")}</span>
      {url && state === "waiting" && (
        <a className="btn" href={url} target="_blank" rel="noopener noreferrer">
          {tr("Rouvrir la page d'autorisation")}
        </a>
      )}
      <button type="button" className="btn ghost" onClick={cancel}>
        {tr("Annuler")}
      </button>
    </span>
  );
}

const GMAIL_SCOPES = "https://www.googleapis.com/auth/gmail.readonly https://www.googleapis.com/auth/gmail.compose";

/**
 * Le client OAuth propre à un serveur : client pré-enregistré chez le fournisseur (Gmail…) ou flux sans navigateur
 * (`client_credentials`). Le secret saisi part au coffre chiffré (`/api/env`) ; la configuration n'en porte que le nom.
 */
function OAuthClientEditor({ server, onSaved }: { server: string; onSaved: () => void }) {
  const cur = useLoad(() => mcpOAuthClient(server));
  const c = cur.data?.client ?? null;
  const blank: Omit<McpOAuthClient, "secret_set"> = { grant: "authorization_code", client_id: "", client_secret_env: "", scope: "", offline: false, token_url: "", send_resource: true };
  const [f, setF] = useState<Omit<McpOAuthClient, "secret_set"> | null>(null);
  const [err, setErr] = useState("");
  const [ok, setOk] = useState("");
  const [secret, setSecret] = useState("");
  const v = f ?? (c ? { ...c, client_secret_env: c.client_secret_env ?? "", scope: c.scope ?? "", token_url: c.token_url ?? "" } : blank);
  const set = (p: Partial<typeof blank>) => setF({ ...v, ...p });
  const save = async (client: typeof blank | null) => {
    setErr("");
    setOk("");
    const value = client ? secret.trim() : "";
    const name = client && secretVarFor(server, client.client_secret_env ?? "", value);
    try {
      await mcpSetOAuthClient(server, client && { ...client, client_secret_env: name, scope: client.scope?.trim() || null, token_url: client.token_url?.trim() || null });
      // Après la configuration : le serveur n'accepte au coffre que les noms qu'elle déclare.
      const stored = value && name ? await storeSecret(name, value) : null;
      setSecret("");
      setF(null);
      setOk(
        stored?.shadowed_by_env
          ? tr("Secret enregistré, mais la variable {0} de .env (ou de l'environnement) reste prioritaire.", name ?? "")
          : client ? tr("Client enregistré.") : tr("Client effacé : enregistrement dynamique."),
      );
    } catch (e) {
      setErr(errorText(e));
    }
    cur.reload();
    onSaved();
  };
  const cc = v.grant === "client_credentials";
  return (
    <details className="tool-pick oauth-client">
      <summary>{c ? tr("Client OAuth : {0}", c.grant === "client_credentials" ? tr("sans navigateur") : c.client_id) : tr("Client OAuth (optionnel)")}</summary>
      <form
        className="form"
        onSubmit={(e) => {
          e.preventDefault();
          void save(v);
        }}
      >
        <p className="muted small">{tr("Exigé par Gmail et Google Workspace.")} <Info about={tr("Client OAuth (optionnel)")}>{tr("Par défaut, Neo enregistre lui-même un client chez le fournisseur. Gmail et Google Workspace exigent un client créé à la main dans votre projet GCP.")}</Info></p>
        <div className="seg" role="tablist" aria-label={tr("Flux")}>
          <button type="button" role="tab" aria-selected={!cc} className={!cc ? "on" : ""} onClick={() => set({ grant: "authorization_code" })}>{tr("Navigateur (utilisateur)")}</button>
          <button type="button" role="tab" aria-selected={cc} className={cc ? "on" : ""} onClick={() => set({ grant: "client_credentials", offline: false })}>{tr("Sans navigateur (client_credentials)")}</button>
        </div>
        <label className="field">{tr("Identifiant du client")}<input className="input" value={v.client_id} onChange={(e) => set({ client_id: e.target.value })} placeholder="xxxx.apps.googleusercontent.com" required /></label>
        <label className="field">{tr("Secret du client")}<input className="input mono" type="password" autoComplete="new-password" value={secret} onChange={(e) => setSecret(e.target.value)} placeholder={c?.secret_set ? tr("Laisser vide pour garder le secret actuel") : "GOCSPX-…"} /></label>
        <label className="field">{tr("Nom de la variable du secret (facultatif)")}<input className="input mono" value={v.client_secret_env ?? ""} onChange={(e) => set({ client_secret_env: e.target.value })} placeholder={secretVarFor(server, "", "x") ?? ""} required={cc && !secret.trim()} /></label>
        {c?.client_secret_env && <p className={`small ${c.secret_set ? "muted" : "error"}`}>{c.secret_set ? tr("Le secret est renseigné.") : tr("La variable {0} n'est pas renseignée sur le serveur.", c.client_secret_env)}</p>}
        <label className="field">{tr("Permissions demandées (scopes, séparés par des espaces)")}<input className="input mono" value={v.scope ?? ""} onChange={(e) => set({ scope: e.target.value })} placeholder={GMAIL_SCOPES} /></label>
        {!v.scope && <div><button type="button" className="btn" onClick={() => set({ scope: GMAIL_SCOPES, offline: true })}>{tr("Remplir pour Gmail")}</button></div>}
        {cc ? (
          <label className="field">{tr("Adresse des jetons (sinon découverte)")}<input className="input mono" type="url" value={v.token_url ?? ""} onChange={(e) => set({ token_url: e.target.value })} placeholder="https://idp.exemple.com/oauth2/token" /></label>
        ) : (
          <label className="check"><input type="checkbox" checked={v.offline} onChange={(e) => set({ offline: e.target.checked })} /> {tr("Accès durable (jeton de rafraîchissement, Google)")}</label>
        )}
        <label className="check"><input type="checkbox" checked={v.send_resource} onChange={(e) => set({ send_resource: e.target.checked })} /> {tr("Envoyer le paramètre « resource » (à couper si le fournisseur le refuse)")}</label>
        <div className="card-actions">
          <button className="btn primary" disabled={!v.client_id.trim()}>{tr("Enregistrer")}</button>
          {c && <button type="button" className="btn ghost" onClick={() => void save(null)}>{tr("Effacer")}</button>}
        </div>
        <Err text={err} />
        {ok && <div className="small" role="status">{ok}</div>}
      </form>
    </details>
  );
}

/** L'adresse publique de Neo, où le fournisseur renvoie le navigateur après l'autorisation (réglage humain). */
function OAuthSettings() {
  const cur = useLoad(mcpOAuthSettings);
  const [val, setVal] = useState<string | null>(null);
  const [err, setErr] = useState("");
  const [ok, setOk] = useState("");
  const base = cur.data?.redirect_base ?? null;
  const here = typeof window !== "undefined" && window.location.protocol === "https:" ? window.location.origin : "";
  const text = val ?? base ?? "";
  const save = (v: string | null) =>
    mcpSetOAuthBase(v)
      .then((r) => {
        setErr("");
        setVal(null);
        setOk(r.redirect_base ? tr("Adresse enregistrée.") : tr("Adresse effacée."));
        cur.reload();
      })
      .catch((e) => {
        setOk("");
        setErr(errorText(e));
      });
  return (
    <section className="panel form oauth-settings" aria-label={tr("Adresse de retour OAuth")}>
      <div className="card-title">{tr("Adresse de retour OAuth")} <Info about={tr("Adresse de retour OAuth")}>{tr("L'adresse publique de ce serveur, en https, sans chemin (ex. https://neo.exemple.fr). Le fournisseur y renvoie le navigateur après l'autorisation ; elle n'est jamais déduite de la requête.")}</Info></div>
      {cur.data && !base && (
        <div className="banner stuck" role="status">
          {tr("À renseigner pour autoriser un serveur.")}
        </div>
      )}
      <form
        className="oauth-set"
        onSubmit={(e) => {
          e.preventDefault();
          void save(text.trim() || null);
        }}
      >
        <input className="input" type="url" inputMode="url" aria-label={tr("Adresse publique de Neo")} placeholder={tr("https://neo.exemple.fr")} value={text} onChange={(e) => setVal(e.target.value)} />
        <div className="card-actions">
          <button className="btn primary" disabled={!text.trim() || text.trim() === base}>
            {tr("Enregistrer")}
          </button>
          {here && here !== text.trim() && (
            <button type="button" className="btn" onClick={() => setVal(here)}>
              {tr("Utiliser {0}", here)}
            </button>
          )}
          {base && (
            <button type="button" className="btn ghost" onClick={() => void save(null)}>
              {tr("Effacer")}
            </button>
          )}
        </div>
      </form>
      {cur.data?.callback_url && (
        <p className="small">
          {tr("À déclarer chez le fournisseur :")} <code data-content>{cur.data.callback_url}</code>
        </p>
      )}
      <Err text={err || cur.err} />
      {ok && <div className="small" role="status">{ok}</div>}
    </section>
  );
}
