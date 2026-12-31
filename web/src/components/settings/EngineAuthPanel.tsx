"use client";

import { tr } from "@/lib/i18n";
import { useState } from "react";
import { Err, useLoad } from "./common";
import { Icon } from "../Icon";
import { askConfirm } from "../Dialogs";
import {
  engineAuth,
  engineDeleteToken,
  engineInstall,
  engineSetLimits,
  engineLogin,
  engineLoginCancel,
  engineLoginCode,
  engineLogout,
  engineSetToken,
  type EngineAuth,
  type EngineLogin,
} from "@/lib/settings";
import { errorText } from "@/lib/rpc";
import { Info } from "../Info";

const STATE: Record<string, [string, string]> & { unknown: [string, string] } = {
  connected: [tr("connecté"), "scheduled"],
  disconnected: [tr("non connecté"), "failed"],
  unknown: [tr("état inconnu"), ""],
};

/** Connexion des harnais externes à leur compte : état, connexion par le navigateur (SSO), jeton d'abonnement. */
export function EngineAuthPanel() {
  const e = useLoad(engineAuth);
  const rows = e.data?.engines ?? [];
  if (e.data && rows.length === 0)
    return (
      <section className="panel form">
        <div className="card-title">{tr("Harnais externes : compte")} <Info about={tr("Harnais externes : compte")}>{tr("Pour vous connecter à Claude Code (OAuth), ajoutez d'abord un fournisseur « Harnais externe : Claude Code » dans Réglages › Modèles › Ajouter un provider ; le bouton « Se connecter » apparaît alors ici.")}</Info></div>
        <p className="muted small">{tr("Aucun harnais déclaré.")}</p>
      </section>
    );
  return (
    <section className="panel form">
      <div className="card-title">{tr("Harnais externes : compte")} <Info about={tr("Harnais externes : compte")}>{tr("La connexion est celle de la CLI sur le serveur : le jeton reste dans son dossier (")}<code>~/.claude</code>{tr("…), jamais dans l'interface.")}</Info></div>
      <Err text={e.err} />
      {rows.map((r) => (
        <Engine key={r.provider} row={r} reload={e.reload} />
      ))}
    </section>
  );
}

function Engine({ row, reload }: { row: EngineAuth; reload: () => void }) {
  const [login, setLogin] = useState<EngineLogin | null>(null);
  const [code, setCode] = useState("");
  const [token, setToken] = useState("");
  const [err, setErr] = useState("");
  const [msg, setMsg] = useState("");
  const [busy, setBusy] = useState(false);
  const [mem, setMem] = useState(String(row.limits?.memory_mb ?? 256));
  const [nice, setNice] = useState(String(row.limits?.nice ?? 10));
  const [timeout, setTimeoutS] = useState(String(row.limits?.timeout_secs ?? 0));
  const [label, tone] = STATE[row.state] ?? STATE.unknown;

  const run = async (f: () => Promise<void>) => {
    setBusy(true);
    setErr("");
    setMsg("");
    try {
      await f();
    } catch (x) {
      setErr(errorText(x));
    } finally {
      setBusy(false);
      reload();
    }
  };
  const start = (mode: string) => {
    // L'onglet s'ouvre pendant le clic : ouvert après la réponse du serveur, le navigateur le bloquerait.
    const tab = window.open("", "_blank");
    return run(async () => {
      try {
        const l = await engineLogin(row.provider, mode);
        setLogin(l);
        if (tab) {
          tab.opener = null;
          tab.location.href = l.url;
        }
      } catch (e) {
        tab?.close();
        throw e;
      }
    });
  };
  return (
    <div className="panel-sub">
      <div>
        <b>{row.provider}</b> <span className={`pill ${tone}`}>{label}</span>
        {row.method && <span className="muted small"> · {tr(row.method)}</span>}
        {row.has_token && <span className="muted small">{" "}{tr("· jeton enregistré")}</span>}
      </div>
      <Err text={err} />
      {row.installed !== undefined && (
        <div className="row-actions">
          <span className={row.installed ? "muted small" : "small error"}>{row.installed ? tr("CLI installée") : tr("CLI introuvable sur le serveur")}</span>
          <button
            type="button"
            className="btn"
            disabled={busy}
            title={row.install_source === "npm" ? tr("npm install {0} dans le dossier du serveur", row.install_package ?? "") : tr("pip install depuis le dépôt GitHub, dans un venv du serveur")}
            onClick={() =>
              void run(async () => {
                setMsg(tr("Installation en cours (une à deux minutes)…"));
                await engineInstall(row.provider);
                setMsg(tr("CLI installée."));
              })
            }
          >
            {row.installed ? tr("Mettre à jour") : row.install_source === "npm" ? tr("Installer (npm)") : tr("Installer (GitHub)")}
          </button>
        </div>
      )}
      {row.can_login && !login && (
        <div className="row-actions">
          <button type="button" className="btn" disabled={busy} onClick={() => void start("claudeai")}>
            <Icon name="gear" size={15} />{" "}{tr("Se connecter")}
          </button>
          {row.sso && (
            <button type="button" className="btn" disabled={busy} onClick={() => void start("sso")}>
              {tr("Connexion SSO")}
            </button>
          )}
          {row.sso && (
            <button type="button" className="btn" disabled={busy} onClick={() => void start("console")}>
              {tr("Console (facturation API)")}
            </button>
          )}
          {row.state === "connected" && (
            <button type="button" className="btn" disabled={busy} onClick={() => void askConfirm({ title: tr("Déconnecter {0} ?", row.provider), help: tr("Les agents qui passent par ce harnais ne pourront plus répondre avant une nouvelle connexion."), ok: tr("Se déconnecter"), danger: true }).then((ok) => void (ok && run(async () => void (await engineLogout(row.provider)))))}>
              {tr("Se déconnecter")}
            </button>
          )}
        </div>
      )}
      {!row.can_login && <p className="muted small">{tr("À connecter sur l'hôte (dans OpenCode :")}{" "}<code>/connect</code>).</p>}
      {row.can_login && !row.verifiable && (
        <p className="muted small">
          {row.login_running ? tr("Connexion en cours : validez dans le navigateur.") : tr("État non vérifiable d'ici : envoyez un message de test.")}
        </p>
      )}
      {login && (
        <div className="banner col">
          <p className="small">
            {tr("Autorisez dans l'onglet qui vient de s'ouvrir (")}<a href={login.url} target="_blank" rel="noopener noreferrer">{tr("ouvrir à nouveau")}</a>).
            {login.device_code && (
              <>
                {" "}
                {tr("Code à saisir :")}{" "}<b>{login.device_code}</b>.
              </>
            )}
          </p>
          {login.accepts_code && (
            <div className="row-actions">
              <input className="input code-field" autoComplete="off" autoCapitalize="none" autoCorrect="off" spellCheck={false} placeholder={tr("Code affiché par la page")} value={code} onChange={(x) => setCode(x.target.value)} aria-label={tr("Code d'autorisation")} />
              <button
                type="button"
                className="btn primary"
                disabled={busy || !code.trim()}
                onClick={() =>
                  void run(async () => {
                    await engineLoginCode(row.provider, code);
                    setLogin(null);
                    setCode("");
                    setMsg(tr("Connecté."));
                  })
                }
              >
                {tr("Valider")}
              </button>
            </div>
          )}
          <div className="row-actions">
            {!login.accepts_code && (
              <button type="button" className="btn" disabled={busy} onClick={() => void run(async () => void setLogin(null))}>
                {tr("C'est fait : vérifier")}
              </button>
            )}
            <button type="button" className="btn" disabled={busy} onClick={() => void run(async () => { await engineLoginCancel(row.provider); setLogin(null); })}>
              {tr("Annuler")}
            </button>
          </div>
        </div>
      )}
      {row.accepts_token && (
        <details>
          <summary className="small">{tr("Jeton d'abonnement longue durée")}</summary>
          <p className="muted small">
            {tr("Sur une machine avec navigateur :")}{" "}<code>claude setup-token</code>{tr(", puis collez le jeton ici. Il est gardé dans le coffre chiffré et transmis à Claude Code ; il n'est jamais relu.")}
          </p>
          <div className="row-actions">
            <input className="input code-field" type="password" autoComplete="off" autoCapitalize="none" autoCorrect="off" spellCheck={false} placeholder="sk-ant-oat…" value={token} onChange={(x) => setToken(x.target.value)} aria-label={tr("Jeton d'abonnement")} />
            <button
              type="button"
              className="btn primary"
              disabled={busy || token.trim().length < 20}
              onClick={() =>
                void run(async () => {
                  await engineSetToken(row.provider, token);
                  setToken("");
                  setMsg(tr("Jeton enregistré."));
                })
              }
            >
              {tr("Enregistrer")}
            </button>
            {row.has_token && (
              <button type="button" className="btn" disabled={busy} onClick={() => void run(async () => void (await engineDeleteToken(row.provider)))}>
                {tr("Retirer")}
              </button>
            )}
          </div>
        </details>
      )}
      {row.limits && (
        <details>
          <summary className="small">{tr("Ressources allouées")}</summary>
          <p className="muted small">
            {tr("Mémoire : plafond du tas Node (les harnais écrits en Node). Priorité : 0 (normale) à 19 (la plus basse). Durée : arrêt d'un tour trop long, 0 = illimité. Un seul harnais tourne à la fois.")}
          </p>
          <div className="row-actions">
            <label className="small">
              {tr("Mémoire (Mo)")}
              <input className="input" inputMode="numeric" value={mem} onChange={(x) => setMem(x.target.value)} aria-label={tr("Mémoire en Mo")} />
            </label>
            <label className="small">
              {tr("Priorité (nice)")}
              <input className="input" inputMode="numeric" value={nice} onChange={(x) => setNice(x.target.value)} aria-label={tr("Priorité nice")} />
            </label>
            <label className="small">
              {tr("Durée max. (s)")}
              <input className="input" inputMode="numeric" value={timeout} onChange={(x) => setTimeoutS(x.target.value)} aria-label={tr("Durée maximale en secondes")} />
            </label>
            <button
              type="button"
              className="btn primary"
              disabled={busy}
              onClick={() =>
                void run(async () => {
                  await engineSetLimits(row.provider, { memory_mb: Number(mem), nice: Number(nice), timeout_secs: Number(timeout) });
                  setMsg(tr("Ressources enregistrées."));
                })
              }
            >
              {tr("Enregistrer")}
            </button>
          </div>
        </details>
      )}
      {msg && <div className="banner ok">{msg}</div>}
    </div>
  );
}
