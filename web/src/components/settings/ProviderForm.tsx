"use client";

import { askConfirm } from "../Dialogs";
import { colon, tr } from "@/lib/i18n";
import { useState } from "react";
import { Err } from "./common";
import { Icon } from "../Icon";
import { deleteProvider, envVars, listProviders, putServerConfig, saveProvider, setEnv, testProvider, type ProviderRow, type ProviderSpec } from "@/lib/settings";
import { ProviderKeyForm, keyErrorText, missingKeyOf } from "../ProviderKey";
import { errorText } from "@/lib/rpc";
import { useLoad } from "./common";
import { Info } from "../Info";

const KINDS: [string, string][] = [
  ["openai-compatible", tr("Compatible OpenAI (Chat Completions)")],
  ["openai-responses", tr("OpenAI Responses")],
  ["anthropic-messages", tr("Anthropic Messages")],
  ["anthropic-vertex", tr("Claude sur Vertex AI")],
  ["engine-claude-code", tr("Harnais externe : Claude Code (CLI)")],
  ["engine-codex", tr("Harnais externe : Codex (CLI)")],
  ["engine-kimi", tr("Harnais externe : Kimi (CLI, bêta)")],
  ["engine-copilot", tr("Harnais externe : GitHub Copilot (CLI, bêta)")],
  ["engine-opencode", tr("Harnais externe : OpenCode (CLI, bêta)")],
];
const ENGINE_CMD: Record<string, string> = { "engine-claude-code": "claude", "engine-codex": "codex", "engine-kimi": "kimi", "engine-copilot": "copilot", "engine-opencode": "opencode" };
const GRANTS: [string, string][] = [
  ["client_credentials", tr("Client credentials (IdP : Okta, Entra ID, Keycloak…)")],
  ["jwt_bearer", tr("Compte de service Google (JWT)")],
  ["google_metadata", tr("Serveur de métadonnées Google (GKE/GCE)")],
  ["client_assertion", "Client credentials + jeton de fichier (K8s)"],
  ["token_exchange", tr("Échange de jeton (RFC 8693)")],
];

/** Fournisseurs courants : choisis dans une liste, ils remplissent le type d'API, l'adresse et le nom de la clé. */
const PRESETS: { id: string; label: string; kind: string; url: string; auth: "key" | "none" }[] = [
  { id: "openrouter", label: "OpenRouter", kind: "openai-compatible", url: "https://openrouter.ai/api/v1", auth: "key" },
  { id: "openai", label: "OpenAI", kind: "openai-compatible", url: "https://api.openai.com/v1", auth: "key" },
  { id: "anthropic", label: "Anthropic", kind: "anthropic-messages", url: "https://api.anthropic.com/v1", auth: "key" },
  { id: "deepseek", label: "DeepSeek", kind: "openai-compatible", url: "https://api.deepseek.com/v1", auth: "key" },
  { id: "moonshot", label: "Moonshot (Kimi)", kind: "openai-compatible", url: "https://api.moonshot.ai/v1", auth: "key" },
  { id: "mistral", label: "Mistral", kind: "openai-compatible", url: "https://api.mistral.ai/v1", auth: "key" },
  { id: "groq", label: "Groq", kind: "openai-compatible", url: "https://api.groq.com/openai/v1", auth: "key" },
  { id: "together", label: "Together AI", kind: "openai-compatible", url: "https://api.together.xyz/v1", auth: "key" },
  { id: "xai", label: "xAI", kind: "openai-compatible", url: "https://api.x.ai/v1", auth: "key" },
  { id: "ollama", label: tr("Ollama (sur cette machine)"), kind: "openai-compatible", url: "http://localhost:11434/v1", auth: "none" },
  { id: "lmstudio", label: tr("LM Studio (sur cette machine)"), kind: "openai-compatible", url: "http://localhost:1234/v1", auth: "none" },
];
const CUSTOM = "custom";
const NEW_VAR = "__new";

/** `clé: valeur` par ligne → table ; une ligne sans `:` est ignorée. */
function pairs(text: string): Record<string, string> {
  const out: Record<string, string> = {};
  for (const line of text.split("\n")) {
    const i = line.indexOf(":");
    if (i > 0 && line.slice(0, i).trim()) out[line.slice(0, i).trim()] = line.slice(i + 1).trim();
  }
  return out;
}

/** Ajouter, tester et retirer un provider de modèles ; les secrets vont dans `.env`, jamais dans la config. */
export function ProviderForm({ onSaved }: { onSaved: () => void }) {
  const known = useLoad(envVars);
  const [preset, setPreset] = useState(CUSTOM);
  const [keyChoice, setKeyChoice] = useState(NEW_VAR);
  const [name, setName] = useState("");
  const [kind, setKind] = useState("openai-compatible");
  const [url, setUrl] = useState("");
  const [auth, setAuth] = useState<"none" | "key" | "oauth">("key");
  const [moreKeys, setMoreKeys] = useState("");
  const [secret, setSecret] = useState("");
  const [grant, setGrant] = useState("client_credentials");
  const [tokenUrl, setTokenUrl] = useState("");
  const [clientId, setClientId] = useState("");
  const [scope, setScope] = useState("");
  const [file, setFile] = useState("");
  const [headers, setHeaders] = useState("");
  const [query, setQuery] = useState("");
  const [command, setCommand] = useState("");
  const [args, setArgs] = useState("");
  const [envText, setEnvText] = useState("");
  const [err, setErr] = useState("");
  const [msg, setMsg] = useState("");
  const [busy, setBusy] = useState(false);
  const [saved, setSaved] = useState("");

  const engine = kind.startsWith("engine-");
  const slug = name.trim().toUpperCase().replace(/[^A-Z0-9]/g, "_");
  const newVar = slug ? `${slug}_API_KEY` : "";
  const keyName = keyChoice === NEW_VAR ? newVar : keyChoice;
  const choosePreset = (id: string) => {
    setPreset(id);
    const p = PRESETS.find((x) => x.id === id);
    if (!p) return;
    setName((n) => (n.trim() && !PRESETS.some((x) => x.id === n.trim()) ? n : p.id));
    setKind(p.kind);
    setUrl(p.url);
    setAuth(p.auth);
    setKeyChoice(NEW_VAR);
  };
  const secretVar = auth === "key" ? keyName : auth === "oauth" ? `${name.toUpperCase().replace(/[^A-Z0-9]/g, "_")}_CLIENT_SECRET` : "";
  const needsSecret = !engine && auth === "key" || (auth === "oauth" && (grant === "client_credentials" || grant === "jwt_bearer"));

  const spec = (): ProviderSpec => {
    if (engine) {
      const s: ProviderSpec = { kind, base_url: "", command: command.trim() || ENGINE_CMD[kind] };
      const a = args.split("\n").map((x) => x.trim()).filter(Boolean);
      if (a.length) s.args = a;
      const e = pairs(envText);
      if (Object.keys(e).length) s.env = e;
      return s;
    }
    const s: ProviderSpec = { kind, base_url: url.trim() };
    if (auth === "key") {
      s.api_key_env = keyName;
      const extra = moreKeys.split("\n").map((x) => x.trim()).filter(Boolean);
      if (extra.length) s.api_key_envs = extra;
    }
    if (auth === "oauth") {
      s.oauth = { grant, ...(tokenUrl && { token_url: tokenUrl.trim() }), ...(clientId && { client_id: clientId.trim() }), ...(needsSecret && { client_secret_env: secretVar }), ...(scope && { scope: scope.trim() }), ...(file && { assertion_file: file.trim() }) };
    }
    const h = pairs(headers);
    const q = pairs(query);
    if (Object.keys(h).length) s.headers = h;
    if (Object.keys(q).length) s.query = q;
    return s;
  };

  const run = async (f: () => Promise<void>) => {
    setBusy(true);
    setErr("");
    setMsg("");
    try {
      await f();
    } catch (e) {
      setErr(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  const save = () =>
    run(async () => {
      await saveProvider(name.trim(), spec());
      if (needsSecret && secret)
        await setEnv(secretVar, secret).catch((e: unknown) => {
          // Le fournisseur, lui, est enregistré.
          setSaved(name.trim());
          onSaved();
          throw new Error(keyErrorText(e, secretVar));
        });
      setSecret("");
      setSaved(name.trim());
      setMsg(tr("Provider enregistré et déjà actif (sans redémarrage). Testez-le."));
      onSaved();
    });
  const test = (n: string) =>
    run(async () => {
      const r = await testProvider(n);
      setMsg(`${n}${colon()}${r.detail}`);
    });
  return (
    <div className="stack-sm">
      <form
        className="form"
        onSubmit={(e) => {
          e.preventDefault();
          save();
        }}
      >
        <label>
          <span className="form-label">{tr("Fournisseur")}</span>
          <select className="input" value={preset} onChange={(e) => choosePreset(e.target.value)}>
            <option value={CUSTOM}>{tr("Autre (passerelle, LiteLLM, harnais externe…)")}</option>
            {PRESETS.map((p) => (
              <option key={p.id} value={p.id}>
                {p.label}
              </option>
            ))}
          </select>
        </label>
        <label>
          <span className="form-label">{tr("Nom")}</span>
          <input className="input" value={name} placeholder="litellm" onChange={(e) => setName(e.target.value)} />
        </label>
        <label>
          <span className="form-label">{tr("Type d'API")}</span>
          <select className="input" value={kind} disabled={preset !== CUSTOM} onChange={(e) => setKind(e.target.value)}>
            {KINDS.map(([k, l]) => (
              <option key={k} value={k}>
                {l}
              </option>
            ))}
          </select>
        </label>
        {engine ? (
          <>
            <div className="banner warn">
              {tr("Les approbations de Neo ne s'appliquent pas à un harnais.")}{" "}
              <Info about={tr("Commande")}>{tr("Le harnais garde sa propre boucle d'outils et ses propres permissions : les approbations de Neo ne s'appliquent pas. Réservé à l'administrateur.")}{" "}{tr("La connexion au compte (OAuth, navigateur ou jeton d'abonnement) se fait après l'enregistrement, dans Réglages › Système › « Harnais externes : compte ».")}</Info>
            </div>
            <label>
              <span className="form-label">{tr("Commande")}</span>
              <input className="input" value={command} placeholder={ENGINE_CMD[kind]} onChange={(e) => setCommand(e.target.value)} />
            </label>
            <label>
              <span className="form-label">{tr("Arguments, un par ligne (ex. --permission-mode puis acceptEdits)")}</span>
              <textarea className="input" rows={2} value={args} onChange={(e) => setArgs(e.target.value)} />
            </label>
            <label>
              <span className="form-label">{tr("Variables d'environnement, « NOM: valeur » ; $")}{"{VAR}"}{" "}{tr("= secret de .env")}</span>
              <textarea className="input" rows={2} value={envText} placeholder="ANTHROPIC_API_KEY: ${ANTHROPIC_API_KEY}" onChange={(e) => setEnvText(e.target.value)} />
            </label>
          </>
        ) : (
          <>
        {preset === CUSTOM ? (
          <label>
            <span className="form-label">{tr("Adresse (base_url)")}</span>
            <input className="input" value={url} placeholder="https://litellm.example.com/v1" onChange={(e) => setUrl(e.target.value)} />
          </label>
        ) : (
          <p className="muted small">{tr("Adresse :")}{" "}<code>{url}</code></p>
        )}
        <label>
          <span className="form-label">{tr("Authentification")}</span>
          <select className="input" value={auth} onChange={(e) => setAuth(e.target.value as "none" | "key" | "oauth")}>
            <option value="key">{tr("Clé d'API")}</option>
            <option value="oauth">{tr("OAuth")}</option>
            <option value="none">{tr("Aucune (Ollama local)")}</option>
          </select>
        </label>
        {auth === "key" && (
          <label>
            <span className="form-label">{tr("Variable de la clé")}</span>
            <select className="input" value={keyChoice} onChange={(e) => setKeyChoice(e.target.value)}>
              <option value={NEW_VAR}>{newVar ? tr("Nouvelle : {0}", newVar) : tr("Nouvelle (d'après le nom)")}</option>
              {Object.keys(known.data ?? {}).map((k) => (
                <option key={k} value={k}>
                  {tr("Existante : {0}", k)}
                </option>
              ))}
            </select>
          </label>
        )}
        {auth === "key" && (
          <label>
            <span className="form-label">{tr("Autres clés, une par ligne (relais en cas de limite)")}</span>
            <textarea className="input" rows={2} value={moreKeys} placeholder="LITELLM_API_KEY_2" onChange={(e) => setMoreKeys(e.target.value)} />
          </label>
        )}
        {auth === "oauth" && (
          <>
            <label>
              <span className="form-label">{tr("Flux")}</span>
              <select className="input" value={grant} onChange={(e) => setGrant(e.target.value)}>
                {GRANTS.map(([k, l]) => (
                  <option key={k} value={k}>
                    {l}
                  </option>
                ))}
              </select>
            </label>
            {grant !== "google_metadata" && (
              <label>
                <span className="form-label">{tr("Point d'accès de jetons (token_url)")}</span>
                <input className="input" value={tokenUrl} placeholder="https://idp.example.com/oauth2/default/v1/token" onChange={(e) => setTokenUrl(e.target.value)} />
              </label>
            )}
            {(grant === "client_credentials" || grant === "client_assertion") && (
              <label>
                <span className="form-label">{tr("Client ID")}</span>
                <input className="input" value={clientId} onChange={(e) => setClientId(e.target.value)} />
              </label>
            )}
            {(grant === "client_assertion" || grant === "token_exchange") && (
              <label>
                <span className="form-label">{tr("Fichier du jeton (chemin absolu)")}</span>
                <input className="input" value={file} placeholder="/var/run/secrets/tokens/neo" onChange={(e) => setFile(e.target.value)} />
              </label>
            )}
            <label>
              <span className="form-label">{tr("Scope (facultatif)")}</span>
              <input className="input" value={scope} onChange={(e) => setScope(e.target.value)} />
            </label>
          </>
        )}
        {needsSecret && (
          <label>
            <span className="form-label">{auth === "key" ? tr("Clé") : tr("Secret du client")}{" "}{tr("(écrit dans .env sous")}{" "}{secretVar || "…"})</span>
            <input className="input" type="password" autoComplete="off" value={secret} onChange={(e) => setSecret(e.target.value)} />
          </label>
        )}
        <label>
          <span className="form-label">{tr("En-têtes fixes (passerelle), un par ligne « nom: valeur » ; $")}{"{VAR}"}{" "}{tr("= secret")}</span>
          <textarea className="input" rows={2} value={headers} placeholder={"x-portkey-api-key: ${PORTKEY}"} onChange={(e) => setHeaders(e.target.value)} />
        </label>
        <label>
          <span className="form-label">{tr("Paramètres de requête fixes, un par ligne")}</span>
          <textarea className="input" rows={2} value={query} placeholder={"api-version: 2024-10-21"} onChange={(e) => setQuery(e.target.value)} />
        </label>
          </>
        )}
        <div className="row-actions">
          <button type="submit" className="btn primary" disabled={busy || !name.trim() || (!engine && !url.trim()) || (!engine && auth === "key" && !keyName)}>
            <Icon name="check" size={15} />{" "}{tr("Enregistrer")}
          </button>
          <button type="button" className="btn" disabled={busy || !saved} onClick={() => test(saved)}>
            <Icon name="refresh" size={15} />{" "}{tr("Tester la connexion")}
          </button>
        </div>
      </form>
      <Err text={err} />
      {msg && <div className="banner ok">{msg}</div>}
    </div>
  );
}

/** Les fournisseurs déclarés : ce qu'ils sont, l'état de leur clé, et de quoi les tester ou les retirer. Un seul est celui par défaut. */
export function ProviderList({ counts, onChanged }: { counts: Record<string, number>; onChanged: () => void }) {
  const list = useLoad(listProviders);
  const [err, setErr] = useState("");
  const [msg, setMsg] = useState("");
  const [busy, setBusy] = useState(false);
  const run = async (f: () => Promise<void>) => {
    setBusy(true);
    setErr("");
    setMsg("");
    try {
      await f();
    } catch (e) {
      setErr(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  const test = (n: string) =>
    run(async () => {
      const r = await testProvider(n);
      if (r.ok) setMsg(`${n}${colon()}${r.detail}`);
      else setErr(`${n}${colon()}${r.detail}`);
    });
  const remove = (n: string) =>
    run(async () => {
      if (!(await askConfirm({ title: tr("Retirer le fournisseur « {0} » ?", n), help: tr("Ses modèles ne seront plus proposés."), ok: tr("Retirer"), danger: true }))) return;
      const r = await deleteProvider(n);
      const extra = [r.uninstalled && tr("programme installé supprimé"), r.token_removed && tr("jeton effacé du coffre")].filter(Boolean);
      setMsg(tr("{0} retiré{1}.", n, extra.length ? ` (${extra.join(", ")})` : ""));
      list.reload();
      onChanged();
    });
  return (
    <div className="stack-sm">
      <Err text={err || list.err} />
      {msg && <div className="banner ok" role="status">{msg}</div>}
      {(list.data?.providers ?? []).length > 1 && (
        <label>
          <span className="form-label">{tr("Fournisseur par défaut")}</span>
          <select
            className="input"
            aria-label={tr("Fournisseur par défaut")}
            value={(list.data?.providers ?? []).find((p) => p.is_default)?.name ?? ""}
            onChange={(e) =>
              void run(async () => {
                const r = await putServerConfig("default_provider", e.target.value);
                setMsg(r.restart_required ? tr("Fournisseur par défaut enregistré : redémarrage requis.") : tr("Fournisseur par défaut enregistré."));
                list.reload();
                onChanged();
              })
            }
          >
            {(list.data?.providers ?? []).filter((p) => p.name !== "default" || p.is_default).map((p) => (
              <option key={p.name} value={p.name}>
                {p.name}
              </option>
            ))}
          </select>
        </label>
      )}
      <ul className="rows" aria-label={tr("Providers déclarés")}>
        {(list.data?.providers ?? []).map((p: ProviderRow) => (
          <li key={p.name} className={missingKeyOf(p) ? "with-key" : undefined}>
            <div className="row-main static">
              <span>
                <b>{p.name}</b>{" "}
                {p.is_default && <span className="badge" title={tr("Le fournisseur des modèles qui n'en précisent pas")}>{tr("par défaut")}</span>}{" "}
                {!p.credentials_set && <span className="badge warn">{tr("secret absent")}</span>}
              </span>
              <span className="muted small">{p.kind} · {p.command || p.base_url} · {p.auth}{p.api_key_envs?.length ? tr(" · {0} clés", p.api_key_envs.length + 1) : ""} · {tr("{0} modèle(s)", counts[p.name] ?? 0)}</span>
            </div>
            <span className="row-actions">
              <button type="button" className="btn" disabled={busy} onClick={() => test(p.name)}>
                {tr("Tester")}
              </button>
              {!p.builtin && !p.is_default && (
                <button type="button" className="btn" disabled={busy} onClick={() => remove(p.name)}>
                  {tr("Retirer")}
                </button>
              )}
            </span>
            {missingKeyOf(p) && (
              <ProviderKeyForm
                provider={p.name}
                envVar={missingKeyOf(p)}
                onSaved={(detail) => {
                  setErr("");
                  setMsg(tr("{0} : clé enregistrée. {1}", p.name, detail));
                  list.reload();
                  onChanged();
                }}
              />
            )}
          </li>
        ))}
      </ul>
    </div>
  );
}
