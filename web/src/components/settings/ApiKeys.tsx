"use client";

import { useState } from "react";
import { askConfirm } from "../Dialogs";
import { Icon } from "../Icon";
import { Info } from "../Info";
import { CopyLine } from "../JobHook";
import { agentName } from "@/lib/agentName";
import { tr } from "@/lib/i18n";
import { errorText } from "@/lib/rpc";
import { ago } from "@/lib/sessions";
import { apiKeys, createApiKey, deleteApiKey, type ApiKey, type Profile } from "@/lib/settings";
import { Err, reveal, useLoad } from "./common";

const DAYS = [30, 90, 365, 0];

/** Quand la clé cesse de marcher. */
function expiry(k: ApiKey, now = Date.now() / 1000): string {
  if (!k.expires_at) return tr("sans expiration");
  const days = Math.ceil((k.expires_at - now) / 86400);
  return days <= 0 ? tr("expirée") : tr("expire dans {0} j", days);
}

/** Les clés avec lesquelles d'autres programmes appellent les agents de la personne (`/v1`). */
export function ApiKeys({ agents }: { agents: Profile[] }) {
  const r = useLoad(apiKeys);
  const [adding, setAdding] = useState(false);
  // La clé n'existe que dans la réponse qui vient de la créer : elle se perd en quittant la page.
  const [made, setMade] = useState<{ name: string; key: string; model: string } | null>(null);
  const title = tr("Clés d'API");
  if (!r.data) return r.err ? <Err text={r.err} /> : null;
  const remove = async (k: ApiKey) => {
    if (!(await askConfirm({ title: tr("Retirer la clé « {0} » ?", k.name), help: tr("Le programme qui s'en sert est refusé tout de suite. Ses conversations restent."), ok: tr("Retirer"), danger: true }))) return;
    await deleteApiKey(k.id).then(r.reload, (e: unknown) => r.setErr(errorText(e)));
  };
  return (
    <section className="panel form" aria-label={title}>
      <div className="card-title">
        {title} <Info about={title}>{tr("Un programme qui sait parler à un service « compatible OpenAI » (une messagerie, un éditeur, un script) peut appeler vos agents avec une clé. Elle n'ouvre que les agents choisis, jamais le reste de neo, et agit en votre nom : mêmes droits, mêmes budgets.")}</Info>
      </div>
      <Err text={r.err} />
      {!r.data.enabled ? (
        <p className="muted small">{tr("L'API est fermée sur ce serveur (api.enabled).")}</p>
      ) : (
        <>
          <p className="muted small">
            {tr("Adresse à donner au programme :")} <code>{`${window.location.origin}/v1`}</code>
          </p>
          {made && (
            <div className="stack" role="status">
              <CopyLine label={tr("Clé")} value={made.key} />
              <CopyLine label={tr("Modèle")} value={made.model} />
              <div className="muted small">{tr("Copiez la clé « {0} » maintenant : elle ne sera plus affichée.", made.name)}</div>
            </div>
          )}
          {r.data.keys.length > 0 && (
            <ul className="rows">
              {r.data.keys.map((k) => (
                <li key={k.id}>
                  <div className="row-main static">
                    <b>{k.name}</b>
                    <span className="muted small">
                      {[k.agents.map((a) => agentName(a)).join(", ") || tr("aucun agent"), expiry(k), k.last_used_at ? tr("servie {0}", ago(k.last_used_at)) : tr("pas encore servie"), k.wait_cards && tr("attend vos accords"), k.memory && tr("écrit la mémoire")].filter(Boolean).join(" · ")}
                    </span>
                  </div>
                  <button type="button" className="icon-btn" aria-label={tr("Retirer {0}", k.name)} title={tr("Retirer {0}", k.name)} onClick={() => void remove(k)}>
                    <Icon name="trash" size={16} />
                  </button>
                </li>
              ))}
            </ul>
          )}
          {adding ? (
            <NewKey
              agents={agents}
              onClose={() => setAdding(false)}
              onMade={(name, key, model) => {
                setMade({ name, key, model });
                setAdding(false);
                r.reload();
              }}
            />
          ) : (
            <div className="card-actions">
              <button type="button" className="btn" onClick={() => setAdding(true)}>{tr("Nouvelle clé")}</button>
            </div>
          )}
        </>
      )}
    </section>
  );
}

function NewKey({ agents, onMade, onClose }: { agents: Profile[]; onMade: (name: string, key: string, model: string) => void; onClose: () => void }) {
  const [name, setName] = useState("");
  const [chosen, setChosen] = useState<string[]>([]);
  const [days, setDays] = useState(90);
  const [wait, setWait] = useState(false);
  const [memory, setMemory] = useState(false);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");
  const submit = () => {
    setBusy(true);
    createApiKey({ name: name.trim(), agents: chosen, wait_cards: wait, memory, ...(days ? { expires_in_days: days } : {}) })
      .then((x) => onMade(x.row.name, x.key, `neo/${x.row.agents[0]}`))
      .catch((e: unknown) => {
        setErr(errorText(e));
        setBusy(false);
      });
  };
  return (
    <form
      ref={reveal}
      className="stack"
      onSubmit={(e) => {
        e.preventDefault();
        submit();
      }}
    >
      <Err text={err} />
      <label className="field">
        {tr("Nom de la clé")}
        <input className="input" value={name} maxLength={80} required placeholder={tr("Le programme qui s'en servira")} onChange={(e) => setName(e.target.value)} />
      </label>
      <fieldset className="field">
        <legend>{tr("Agents que la clé ouvre")}</legend>
        {agents.map((a) => (
          <label key={a.name} className="check">
            <input type="checkbox" checked={chosen.includes(a.name)} onChange={(e) => setChosen(e.target.checked ? [...chosen, a.name] : chosen.filter((x) => x !== a.name))} /> {agentName(a.name, a.display_name)}
          </label>
        ))}
      </fieldset>
      <label className="field">
        {tr("Durée")}
        <select className="input" value={days} onChange={(e) => setDays(Number(e.target.value))}>
          {DAYS.map((d) => (
            <option key={d} value={d}>{d ? tr("{0} jours", d) : tr("Sans expiration")}</option>
          ))}
        </select>
      </label>
      <label className="check">
        <input type="checkbox" checked={wait} onChange={(e) => setWait(e.target.checked)} /> {tr("Attendre mon accord dans neo quand une action en demande un")}
      </label>
      <p className="muted small">{tr("Sinon l'action est refusée, et la réponse le dit. Un programme ne peut jamais approuver lui-même.")}</p>
      <label className="check">
        <input type="checkbox" checked={memory} onChange={(e) => setMemory(e.target.checked)} /> {tr("Laisser l'agent écrire sa mémoire pendant ces appels")}
      </label>
      <div className="card-actions">
        <button className="btn primary" disabled={busy || !name.trim() || !chosen.length}>{tr("Créer la clé")}</button>
        <button type="button" className="btn ghost" onClick={onClose}>{tr("Annuler")}</button>
      </div>
    </form>
  );
}
