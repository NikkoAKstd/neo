"use client";

import { useEffect, useState } from "react";
import { askConfirm } from "../Dialogs";
import { Icon } from "../Icon";
import { CopyLine } from "../JobHook";
import { agentName } from "@/lib/agentName";
import {
  addressProblem, channelId, closeChatPlatform, isGuid, saveChatSetup, setupReason, slackCreateUrl, teamsPackage,
  type ChatChannel, type ChatPlatform, type ChatSecret, type ChatSetup,
} from "@/lib/chatSetup";
import { copyText } from "@/lib/clipboard";
import { locale, tr } from "@/lib/i18n";
import { errorText } from "@/lib/rpc";
import { profiles, type Profile } from "@/lib/settings";
import { reveal } from "./common";

const SECRET_LABELS: Record<string, string> = {
  app_token: tr("Jeton d'application (xapp-…)"),
  bot_token: tr("Jeton du bot (xoxb-…)"),
  secret: tr("Valeur du secret client"),
};

/** Les étapes pour relier Slack ou Teams : créer l'application là-bas, coller ce qu'elle donne, choisir qui répond. */
export function ChatSetupForm({ platform, name, setup, onDone, onCancel }: { platform: ChatPlatform; name: string; setup: ChatSetup; onDone: (said: string) => void; onCancel: () => void }) {
  const now = setup[platform];
  const [agents, setAgents] = useState<Profile[]>([]);
  const [secrets, setSecrets] = useState<Record<string, string>>({});
  const [appId, setAppId] = useState(setup.teams.app_id);
  const [tenant, setTenant] = useState(setup.teams.tenant_id);
  const [url, setUrl] = useState(setup.public_url || window.location.origin);
  // Rien n'est encore ouvert : la langue de la personne, sinon celle déjà choisie.
  const [language, setLanguage] = useState<string>(setup.slack.enabled || setup.teams.enabled ? setup.language : locale());
  const [agent, setAgent] = useState(now.agent);
  const [channels, setChannels] = useState<ChatChannel[]>(now.channels);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");
  const [bad, setBad] = useState<{ field: string; text: string } | null>(null);
  const [copied, setCopied] = useState(false);
  useEffect(() => {
    profiles().then(setAgents).catch((e) => setErr(errorText(e)));
  }, []);
  const address = platform === "teams" ? addressProblem(url) : "";

  const under = (field: string) => bad?.field === field && <span className="field-error" role="alert">{bad.text}</span>;
  const run = async (what: () => Promise<void>) => {
    setBusy(true);
    setErr("");
    setBad(null);
    await what().catch((e: unknown) => setErr(errorText(e)));
    setBusy(false);
  };
  const save = () =>
    run(async () => {
      const typed = Object.fromEntries(Object.entries(secrets).map(([k, v]) => [k, v.trim()]).filter(([, v]) => v));
      const list = channels.map((c) => ({ id: channelId(platform, c.id), agent: c.agent })).filter((c) => c.id);
      const r = await saveChatSetup(platform, {
        public_url: url.trim().replace(/\/+$/, ""), language, agent, channels: list, ...typed,
        ...(platform === "teams" ? { app_id: appId.trim(), tenant_id: tenant.trim() } : {}),
      });
      if (!r.ok) {
        setBad({ field: r.field, text: setupReason(platform, r.reason) });
        return;
      }
      const said = [r.workspace ? tr("{0} accepte ces réglages (espace « {1} »).", name, r.workspace) : tr("{0} accepte ces réglages.", name)];
      if (r.missing.length) said.push(tr("Il manque des droits au bot : {0}. Ajoutez-les dans Slack, puis réinstallez l'application.", r.missing.join(", ")));
      onDone(said.join(" "));
    });
  const close = async () => {
    if (!(await askConfirm({ title: tr("Fermer {0} ?", name), help: tr("Au prochain redémarrage, plus personne ne pourra parler à vos agents depuis {0}. Les réglages et les comptes liés sont gardés.", name), ok: tr("Fermer"), danger: true }))) return;
    await run(async () => {
      await closeChatPlatform(platform);
      onDone(tr("{0} sera fermé au redémarrage.", name));
    });
  };
  const download = () =>
    run(async () => {
      const href = URL.createObjectURL(await teamsPackage(appId.trim(), url.trim().replace(/\/+$/, "")));
      const a = document.createElement("a");
      a.href = href;
      a.download = "neo-teams.zip";
      a.click();
      setTimeout(() => URL.revokeObjectURL(href), 10_000);
    });

  const secret = (s: ChatSecret) => (
    <label key={s.field} className="field">
      {SECRET_LABELS[s.field] ?? s.name}
      <input
        className="input mono" type="password" autoComplete="new-password" value={secrets[s.field] ?? ""}
        disabled={s.from_env} aria-invalid={bad?.field === s.field || undefined}
        placeholder={s.from_env ? tr("Donné par l'environnement du serveur ({0})", s.name) : s.set ? tr("Déjà enregistré : laisser vide pour le garder") : ""}
        onChange={(e) => setSecrets({ ...secrets, [s.field]: e.target.value })}
      />
      {under(s.field)}
    </label>
  );
  const pick = (value: string, label: string, onChange: (v: string) => void) => (
    <select className="input" value={value} aria-label={label} onChange={(e) => onChange(e.target.value)}>
      {!agents.some((a) => a.name === value) && <option value={value}>{value}</option>}
      {agents.map((a) => <option key={a.name} value={a.name}>{agentName(a.name, a.display_name)}</option>)}
    </select>
  );
  const link = (href: string, text: string) => <a href={href} target="_blank" rel="noopener noreferrer">{text}</a>;
  const field = (id: string, label: string, value: string, set: (v: string) => void, placeholder: string) => (
    <label className="field">
      {label}
      <input className="input mono" value={value} placeholder={placeholder} spellCheck={false} aria-invalid={bad?.field === id || undefined} onChange={(e) => set(e.target.value)} />
      {under(id)}
    </label>
  );
  const addressField = field("public_url", tr("Adresse de neo"), url, setUrl, "https://neo.example.com");

  return (
    <form className="panel-sub chat-setup" ref={reveal} aria-label={tr("Connecter {0}", name)} onSubmit={(e) => { e.preventDefault(); void save(); }}>
      <ol className="chat-steps">
        {platform === "slack" ? (
          <>
            <li>
              <b>{tr("Créez l'application dans Slack")}</b>
              <p className="muted small">{tr("Choisissez l'espace de travail et validez : les droits sont déjà remplis.")}</p>
              <div className="card-actions">
                <a className="btn" href={slackCreateUrl(setup.slack.manifest)} target="_blank" rel="noopener noreferrer"><Icon name="link" size={14} /> {tr("Créer dans Slack")}</a>
                <button type="button" className="btn ghost" onClick={() => void copyText(setup.slack.manifest).then(setCopied)}>{copied ? tr("Copié") : tr("Copier le manifeste")}</button>
              </div>
            </li>
            <li>
              <b>{tr("Collez ses deux jetons")}</b>
              <p className="muted small">{tr("Le premier : Basic Information → App-Level Tokens, avec le droit connections:write. Le second : Install App, une fois l'application installée.")}</p>
              {setup.slack.secrets.map(secret)}
            </li>
          </>
        ) : (
          <>
            <li>
              <b>{tr("Vérifiez l'adresse que Microsoft appellera")}</b>
              <p className="muted small">{tr("Elle doit être joignable depuis Internet, en https.")}</p>
              {addressField}
              {address && <p className="error small" role="status">{address}</p>}
            </li>
            <li>
              <b>{tr("Enregistrez un bot chez Microsoft")}</b>
              <p className="muted small">
                {tr("Dans le")} {link("https://dev.teams.microsoft.com/bots", tr("Developer Portal de Teams"))} {tr("ou avec une ressource Azure Bot, pour un seul annuaire (single tenant). Activez le canal Teams, créez un secret client et donnez cette adresse au bot :")}
              </p>
              <CopyLine label={tr("Adresse du bot")} value={`${url.trim().replace(/\/+$/, "")}/api/chat/teams`} />
              {field("app_id", tr("Identifiant d'application"), appId, setAppId, "00000000-0000-0000-0000-000000000000")}
              {field("tenant_id", tr("Identifiant de l'annuaire (tenant)"), tenant, setTenant, "00000000-0000-0000-0000-000000000000")}
              {setup.teams.secrets.map(secret)}
            </li>
            <li>
              <b>{tr("Ajoutez l'application à Teams")}</b>
              <p className="muted small">{tr("Centre d'administration de Teams : Applications Teams → Gérer les applications → Charger.")}</p>
              <div className="card-actions">
                <button type="button" className="btn" disabled={busy || !isGuid(appId) || !!address} onClick={() => void download()}><Icon name="download" size={14} /> {tr("Télécharger l'application")}</button>
              </div>
            </li>
          </>
        )}
        <li>
          <b>{tr("Choisissez qui répond")}</b>
          <label className="field">{tr("Agent des messages directs")}{pick(agent, tr("Agent des messages directs"), setAgent)}</label>
          {under("agent")}
          <div className="stack">
            <span className="form-label">{tr("Canaux ouverts")}</span>
            <p className="muted small">{tr("Un canal est lu par tous ses membres : il reste fermé tant qu'il n'est pas ici. Collez son lien ou son identifiant, puis invitez neo dans le canal.")}</p>
            {channels.map((c, i) => {
              const set = (v: Partial<ChatChannel>) => setChannels(channels.map((x, j) => (j === i ? { ...x, ...v } : x)));
              return (
                <div key={i} className="chat-channel">
                  <input className="input mono" value={c.id} aria-label={tr("Lien ou identifiant du canal {0}", i + 1)} placeholder={platform === "slack" ? "C0123456789" : "19:…@thread.tacv2"} onChange={(e) => set({ id: e.target.value })} onBlur={() => set({ id: channelId(platform, c.id) })} />
                  {pick(c.agent, tr("Agent du canal {0}", i + 1), (v) => set({ agent: v }))}
                  <button type="button" className="icon-btn" aria-label={tr("Retirer le canal {0}", i + 1)} title={tr("Retirer le canal {0}", i + 1)} onClick={() => setChannels(channels.filter((_, j) => j !== i))}><Icon name="trash" size={16} /></button>
                </div>
              );
            })}
            {under("channels")}
            <button type="button" className="btn ghost" onClick={() => setChannels([...channels, { id: "", agent }])}><Icon name="plus" size={14} /> {tr("Ouvrir un canal")}</button>
          </div>
          {platform === "slack" && addressField}
          <label className="field">
            {tr("Langue des messages de neo")}
            <select className="input" value={language} onChange={(e) => setLanguage(e.target.value)}>
              <option value="fr">{tr("Français")}</option>
              <option value="en">{tr("Anglais")}</option>
            </select>
          </label>
        </li>
      </ol>
      {err && <p className="inline-error" role="alert">{err}</p>}
      <div className="card-actions">
        <button type="submit" className="btn primary" disabled={busy || (platform === "teams" && !!address)}>{busy ? tr("Vérification…") : tr("Vérifier et enregistrer")}</button>
        <button type="button" className="btn ghost" disabled={busy} onClick={onCancel}>{tr("Annuler")}</button>
        {now.enabled && <button type="button" className="btn danger" disabled={busy} onClick={() => void close()}>{tr("Fermer {0}", name)}</button>}
      </div>
    </form>
  );
}
