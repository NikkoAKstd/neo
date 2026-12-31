"use client";

import { useEffect, useState } from "react";
import { askConfirm } from "../Dialogs";
import { Icon } from "../Icon";
import { Info } from "../Info";
import { CopyLine } from "../JobHook";
import { tr } from "@/lib/i18n";
import { errorText } from "@/lib/rpc";
import { ago } from "@/lib/sessions";
import { chatSetup, setupReason, type ChatPlatform, type ChatSetup } from "@/lib/chatSetup";
import { chatAccounts, chatCode, confirmChatAccount, getRole, removeChatAccount, type ChatAccount } from "@/lib/settings";
import { ChatSetupForm } from "./ChatSetupForm";
import { Err, useLoad } from "./common";
import { RestartButton } from "./RestartButton";

const NAMES: Record<string, string> = { slack: "Slack", teams: "Teams" };
/** Pendant qu'un code est affiché : le compte qui l'envoie apparaît sans recharger la page. */
const POLL_MS = 3000;

/** Où en est une plateforme, pour l'administrateur : ce qui marche, ou ce qui manque et pourquoi. */
function stateOf(p: ChatPlatform, s: ChatSetup): { text: string; tone: string; why?: string } {
  const now = s[p];
  if (now.pending) return { text: tr("redémarrage en attente"), tone: "paused" };
  if (!now.enabled) return { text: tr("fermé"), tone: "" };
  if (p === "slack") {
    if (now.connected) return { text: tr("connecté"), tone: "scheduled" };
    const why = s.slack.problem;
    return { text: tr("pas connecté"), tone: "paused", why: why ? setupReason("slack", why) : tr("La connexion est en cours.") };
  }
  const missing = now.secrets.some((x) => !x.set);
  if (missing) return { text: tr("pas connecté"), tone: "paused", why: setupReason("teams", "needed") };
  return s.teams.heard_at
    ? { text: tr("connecté"), tone: "scheduled", why: tr("Dernier message reçu de Teams {0}.", ago(s.teams.heard_at)) }
    : { text: tr("ouvert"), tone: "scheduled", why: tr("Aucun message reçu de Teams depuis le démarrage. Si vous en avez envoyé un, Microsoft ne joint pas l'adresse de neo.") };
}

/** Relier Slack et Teams : réservé aux administrateurs, le serveur refuse ces réglages aux autres. */
function ChatPlatforms({ onChange }: { onChange: () => void }) {
  const r = useLoad(chatSetup);
  const [editing, setEditing] = useState<ChatPlatform | null>(null);
  const [said, setSaid] = useState("");
  if (!r.data) return r.err ? <Err text={r.err} /> : null;
  const setup = r.data;
  const all: ChatPlatform[] = ["slack", "teams"];
  return (
    <>
      <Err text={r.err} />
      {(said || all.some((p) => setup[p].pending)) && (
        <div className="banner" role="status">
          {said || tr("Des réglages attendent un redémarrage du serveur.")} {all.some((p) => setup[p].pending) && <RestartButton />}
        </div>
      )}
      <ul className="rows">
        {all.filter((p) => !editing || p === editing).map((p) => {
          const s = stateOf(p, setup);
          const name = NAMES[p]!;
          return (
            <li key={p}>
              <div className="row-main static">
                <span><b>{name}</b> <span className={`pill ${s.tone}`}>{s.text}</span></span>
                {s.why && <span className="muted small">{s.why}</span>}
              </div>
              {editing !== p && (
                <button type="button" className="btn" aria-label={setup[p].enabled ? tr("Modifier {0}", name) : tr("Connecter {0}", name)} onClick={() => { setSaid(""); setEditing(p); }}>
                  {setup[p].enabled ? tr("Modifier") : tr("Connecter")}
                </button>
              )}
            </li>
          );
        })}
      </ul>
      {editing && (
        <ChatSetupForm key={editing} platform={editing} name={NAMES[editing]!} setup={setup} onCancel={() => setEditing(null)} onDone={(text) => { setEditing(null); setSaid(text); r.reload(); onChange(); }} />
      )}
    </>
  );
}

/** Les comptes Slack et Teams depuis lesquels la personne parle à ses agents. */
export function ChatAccounts() {
  const r = useLoad(chatAccounts);
  const [code, setCode] = useState<{ text: string; until: number } | null>(null);
  const [busy, setBusy] = useState(false);
  const [admin, setAdmin] = useState(false);
  useEffect(() => {
    getRole().then((x) => setAdmin(x.role === "admin")).catch(() => undefined);
  }, []);
  const title = tr("Slack et Teams");
  const { reload } = r;
  const waits = !!r.data?.waiting.length;
  useEffect(() => {
    if (!code || waits) return;
    const t = setInterval(() => {
      if (Date.now() > code.until) setCode(null);
      else reload();
    }, POLL_MS);
    return () => clearInterval(t);
  }, [code, waits, reload]);
  if (!r.data) return r.err ? <Err text={r.err} /> : null;
  const open = r.data.platforms.filter((p) => p.open);
  const act = async (what: () => Promise<unknown>) => {
    setBusy(true);
    await what().then(reload, (e: unknown) => r.setErr(errorText(e)));
    setBusy(false);
  };
  const remove = async (a: ChatAccount) => {
    if (!(await askConfirm({ title: tr("Retirer le compte « {0} » ?", a.name), help: tr("Il ne pourra plus parler à vos agents. Les conversations restent dans neo."), ok: tr("Retirer"), danger: true }))) return;
    await act(() => removeChatAccount(a.id));
  };
  const name = (p: string) => NAMES[p] ?? p;
  return (
    <section className="panel form" aria-label={title}>
      <div className="card-title">
        {title} <Info about={title}>{tr("Parlez à vos agents en message direct, ou dans les canaux qu'un administrateur a ouverts. Chaque fil est une conversation de neo, en votre nom : mêmes droits, mêmes budgets. Un accord se donne dans le fil ou dans neo.")}</Info>
      </div>
      <Err text={r.err} />
      {admin && <ChatPlatforms onChange={reload} />}
      {open.length === 0 && r.data.accounts.length === 0 ? (
        !admin && <p className="muted small">{tr("Slack et Teams ne sont pas reliés à ce serveur : un administrateur peut le faire ici.")}</p>
      ) : (
        <>
          {!admin && open.filter((p) => !p.connected).map((p) => (
            <p key={p.name} className="muted small" role="status">{tr("neo n'est pas connecté à {0} : un administrateur voit pourquoi sur cet écran.", name(p.name))}</p>
          ))}
          {r.data.waiting.map((a) => (
            <div key={a.id} className="stack" role="status">
              <div>{tr("Ce compte {0} a envoyé votre code : « {1} » ({2}). Est-ce bien vous ?", name(a.platform), a.name, a.account)}</div>
              <div className="card-actions">
                <button type="button" className="btn primary" disabled={busy} onClick={() => { setCode(null); void act(() => confirmChatAccount(a.id)); }}>{tr("Oui, lier ce compte")}</button>
                <button type="button" className="btn ghost" disabled={busy} onClick={() => { setCode(null); void act(() => removeChatAccount(a.id)); }}>{tr("Non, refuser")}</button>
              </div>
            </div>
          ))}
          {r.data.accounts.length > 0 && (
            <ul className="rows">
              {r.data.accounts.map((a) => (
                <li key={a.id}>
                  <div className="row-main static">
                    <b>{a.name}</b>
                    <span className="muted small">{`${name(a.platform)} · ${tr("lié {0}", ago(a.created_at ?? 0))}`}</span>
                  </div>
                  <button type="button" className="icon-btn" aria-label={tr("Retirer {0}", a.name)} title={tr("Retirer {0}", a.name)} onClick={() => void remove(a)}>
                    <Icon name="trash" size={16} />
                  </button>
                </li>
              ))}
            </ul>
          )}
          {code && !waits && (
            <div className="stack" role="status">
              <CopyLine label={tr("Message à envoyer")} value={`link ${code.text}`} />
              <div className="muted small">{tr("Envoyez-le à neo en message direct ({0}), dans les 10 minutes. Revenez ici ensuite : il faudra confirmer le compte.", open.map((p) => name(p.name)).join(", "))}</div>
            </div>
          )}
          {open.length > 0 && (
            <div className="card-actions">
              <button
                type="button"
                className="btn"
                disabled={busy}
                onClick={() => void act(() => chatCode().then((c) => setCode({ text: c.code, until: Date.now() + c.expires_in * 1000 })))}
              >
                {code ? tr("Un autre code") : tr("Lier un compte")}
              </button>
            </div>
          )}
        </>
      )}
    </section>
  );
}
