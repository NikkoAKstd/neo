"use client";

import { colon, intlLocale, tr } from "@/lib/i18n";
import { Menu } from "../Menu";
import { useState } from "react";
import { ConfigPanel } from "./ConfigPanel";
import { PANELS, txt } from "@/lib/configMeta";
import { Err, useLoad } from "./common";
import { askConfirm, askText } from "../Dialogs";
import { errorText } from "@/lib/rpc";
import { ago } from "@/lib/sessions";
import { compact } from "@/lib/settings";
import {
  dbBackupNow,
  download,
  getDeployment,
  listAudit,
  listDbBackups,
  listUsers,
  purgeUser,
  setUserDisabled,
  verifyAudit,
  type OrgUser,
  transferSessions, type Work,
  userAccess,
  userDeparture,
  type Departure,
} from "@/lib/governance";
import { Info } from "../Info";

const ROLE_LABEL: Record<string, string> = {
  admin: tr("Administrateur"),
  operator: tr("Opérateur"),
  reader: tr("Lecteur"),
};

const fmtTime = (ms: number) => new Date(ms).toLocaleString(intlLocale(), { dateStyle: "short", timeStyle: "medium" });
const mib = (b: number) => `${(b / 1048576).toLocaleString(intlLocale(), { maximumFractionDigits: 1 })} ${tr("Mio")}`;

const featureNames: Record<string, () => string> = {
  code_access: () => tr("Mode Code"),
  shared_token_access: () => tr("Jeton GitHub ou GitLab du serveur"),
  share_access: () => tr("Liens de partage"),
  api_key_access: () => tr("Clés d'API"),
  chat_access: () => tr("Slack et Teams"),
  computer_access: () => tr("Contrôle d'un ordinateur"),
  workflow_access: () => tr("Mode Matrix et workflows"),
  room_access: () => tr("Salons"),
  kanban_access: () => tr("Tableau Kanban"),
  cron_access: () => tr("Tâches planifiées"),
  oracle_access: () => tr("Oracle"),
};

/** Mode de déploiement et garde-fous en vigueur. */
function DeploymentPanel() {
  const d = useLoad(getDeployment);
  const v = d.data;
  const on = (b: boolean) => (b ? tr("actif") : tr("inactif"));
  return (
    <section className="panel form">
      <div className="card-title">
        {tr("Mode de déploiement")}{colon()}<b>{v ? (v.mode === "enterprise" ? tr("Entreprise") : tr("Personnel")) : "…"}</b>
        <Info about={tr("Mode de déploiement")}>{tr("Se règle dans les écrans « Identité et SSO », « Plafonds et budgets » et « Audit et conservation » de cet onglet.")}</Info>
      </div>
      <Err text={d.err} />
      {v && (
        <ul className="muted small" style={{ margin: 0, paddingLeft: 18 }}>
          <li>{tr("Cloisonnement des sessions par login :")} {on(v.session_isolation)}</li>
          <li>{tr("Journal d'audit :")} {on(v.audit)}</li>
          <li>{tr("Métriques Prometheus (/metrics) :")} {on(v.metrics)}</li>
          <li>{tr("Copies périodiques de la base :")} {on(v.db_backup)}</li>
          <li>{v.retention_days ? tr("Conservation des conversations : {0} jours", v.retention_days) : tr("Conservation des conversations : illimitée")}</li>
          {v.retention_due_week !== undefined && <li>{tr("Conversations supprimées par cette règle dans les 7 jours : {0}", v.retention_due_week)}</li>}
          {v.pinned_retention_days ? <li>{tr("Conversations épinglées : {0} jours", v.pinned_retention_days)}</li> : null}
          {v.scheduled_retention_days ? <li>{tr("Conversations des tâches planifiées : {0} jours", v.scheduled_retention_days)}</li> : null}
          {Object.entries(v.retention_agents ?? {}).map(([agent, days]) => <li key={agent}>{tr("Conversations de l'agent « {0} » : {1} jours, à la place de la durée générale", agent, days)}</li>)}
          {v.retention_deleted_month ? <li>{tr("Conversations supprimées par la conservation ces 30 derniers jours : {0}", v.retention_deleted_month)}</li> : null}
          {v.retention_holds ? <li>{tr("Séquestres, sur des personnes ou des conversations : {0}", v.retention_holds)}</li> : null}
          {Object.entries(v.feature_access ?? {}).map(([setting, list]) => (
            <li key={setting}>{tr("{0} : réservé à {1}", featureNames[setting]?.() ?? setting, list.length ? list.join(", ") : tr("les administrateurs seuls"))}</li>
          ))}
          {v.mode === "enterprise" && <li>{v.rate_limit_per_min ? tr("Limite : {0} requêtes par minute et par login", v.rate_limit_per_min) : tr("Pas de limite de requêtes")}</li>}
        </ul>
      )}
    </section>
  );
}

function UserRow({ u, others, onChange, setErr, setDone, onDeparture }: { u: OrgUser; others: string[]; onChange: () => void; setErr: (s: string) => void; setDone: (s: string) => void; onDeparture: (d: Departure) => void }) {
  const handOver = async (only?: Work) => {
    const to = (await askText({ title: tr("Confier le travail de {0}", u.login), help: only === "conversations" ? tr("Seules ses conversations passent à la personne indiquée. Logins connus : {0}", others.join(", ")) : only === "artifacts" ? tr("Seuls ses artefacts et leurs dossiers passent à la personne indiquée. Logins connus : {0}", others.join(", ")) : tr("Ses conversations, ses artefacts et leurs dossiers passent à la personne indiquée. Ce que les agents ont retenu d'elle ne la suit pas. Logins connus : {0}", others.join(", ")), label: tr("Login de la personne qui reprend"), ok: tr("Confier") }))?.trim();
    if (!to) return;
    const login = others.find((o) => o.toLowerCase() === to.toLowerCase());
    if (!login) {
      setErr(tr("« {0} » n'est pas un login connu.", to));
      return;
    }
    await act(async () => {
      const r = await transferSessions(u.login, login, only);
      setDone(tr("{0} conversation(s) et {1} artefact(s) confiés à {2}.", r.transferred, r.artifacts, login));
    });
  };
  const prepareDeparture = () => act(async () => onDeparture(await userDeparture(u.login)));
  // Disabling and erasing remove the sign-ins here: GitHub and GitLab are not asked.
  const revoke = (signedOut?: string[]) => {
    if (signedOut?.length) setDone(tr("Connexions retirées : {0}. Révoquez aussi l'accès là-bas : neo ne le leur demande pas.", signedOut.join(", ")));
  };
  const erase = () =>
    act(async () => {
      const d = await userDeparture(u.login);
      const help = [
        tr("Seront supprimés définitivement : {0} conversation(s), {1} artefact(s), {2} lien(s) de partage, {3} tâche(s) planifiée(s).", d.sessions, d.artifacts, d.shared_links, d.scheduled_tasks),
        tr("Ce que d'autres lisaient par un lien ou un artefact de cette personne ne leur sera plus accessible. Pour le confier d'abord à un collègue, annulez et choisissez « Confier son travail à… »."),
      ].join(" ");
      if (await askConfirm({ title: tr("Effacer les données de {0} ?", u.login), help, ok: tr("Effacer"), danger: true })) revoke((await purgeUser(u.login)).signed_out);
    });
  const showAccess = () =>
    act(async () => {
      const r = await userAccess(u.login);
      const usable = r.agents.join(", ") || tr("aucun");
      setDone(r.closed.length ? tr("Agents ouverts à {0} : {1}. Fermés : {2}.", u.login, usable, r.closed.join(", ")) : tr("Agents ouverts à {0} : {1}.", u.login, usable));
    });
  const act = async (f: () => Promise<unknown>) => {
    setErr("");
    try {
      await f();
      onChange();
    } catch (e) {
      setErr(errorText(e).includes("your own login") ? tr("Vous ne pouvez pas désactiver ou effacer votre propre compte.") : errorText(e));
    }
  };
  return (
    <tr className={u.disabled ? "muted" : undefined}>
      <td>
        {u.login}
        {u.groups.length > 0 && <div className="muted small">{u.groups.join(", ")}</div>}
      </td>
      <td data-label={tr("Rôle")}>{ROLE_LABEL[u.role] ?? u.role}</td>
      <td data-label={tr("Sessions")}>{u.sessions}</td>
      <td data-label={tr("Jetons (30 j)")}>{compact(u.tokens_30d.input + u.tokens_30d.output)}</td>
      <td data-label={tr("Vu")}>{ago(Math.floor(u.last_seen / 1000))}</td>
      <td>
        <div className="row-actions" style={{ margin: 0 }}>
          <Menu
            label={tr("Actions de l'utilisateur {0}", u.login)}
            items={[
              { label: tr("Exporter ses données"), icon: "download", onSelect: () => void act(() => download(`/api/users/${encodeURIComponent(u.login)}/export`, `neo-${u.login}.json`)) },
              {
                label: u.disabled ? tr("Réactiver") : tr("Désactiver"),
                icon: "shield",
                onSelect: () =>
                  void (u.disabled ? Promise.resolve(true) : askConfirm({ title: tr("Désactiver {0} ?", u.login), help: tr("Cette personne ne pourra plus se connecter. Ses conversations restent, et vous pourrez la réactiver."), ok: tr("Désactiver"), danger: true })).then(
                    (ok) => void (ok && act(async () => revoke((await setUserDisabled(u.login, !u.disabled)).signed_out))),
                  ),
              },
              { label: tr("Préparer son départ"), icon: "download", onSelect: () => void prepareDeparture() },
              { label: tr("Voir ses agents"), icon: "shield", onSelect: () => void showAccess() },
              { label: tr("Confier son travail à…"), icon: "rooms", disabled: others.length === 0, onSelect: () => void handOver() },
              { label: tr("Confier ses conversations à…"), icon: "rooms", disabled: others.length === 0, onSelect: () => void handOver("conversations") },
              { label: tr("Confier ses artefacts à…"), icon: "rooms", disabled: others.length === 0, onSelect: () => void handOver("artifacts") },
              { kind: "separator" },
              {
                label: tr("Effacer ses données"),
                icon: "trash",
                danger: true,
                onSelect: () => void erase(),
              },
            ]}
          />
        </div>
      </td>
    </tr>
  );
}

/** What a person has, and what happens to it: the actions stay those of their row. */
function DeparturePanel({ login, d, onClose }: { login: string; d: Departure; onClose: () => void }) {
  const rows: Array<[string, string | number]> = [
    [tr("Conversations"), d.sessions],
    [tr("Artefacts"), d.artifacts],
    [tr("Tâches planifiées"), d.scheduled_tasks],
    [tr("Tâches du Kanban non terminées"), d.kanban_tasks],
    [tr("Liens de partage"), d.shared_links],
    [tr("Clés d'API"), d.api_keys],
    [tr("Comptes Slack et Teams liés"), d.chat_accounts],
    [tr("Connexions à des services"), d.sign_ins.join(", ") || tr("aucun")],
  ];
  return (
    <div className="form" role="region" aria-label={tr("Départ de {0}", login)}>
      <div className="card-title">{tr("Départ de {0}", login)}</div>
      <ul className="muted small" style={{ margin: 0, paddingLeft: 18 }}>
        {rows.map(([name, value]) => <li key={name}>{name}{colon()}<b>{value}</b></li>)}
      </ul>
      <p className="muted small">{tr("Dans l'ordre : confiez son travail (conversations et artefacts), exportez ses données, puis désactivez le compte. Les liens de partage et les connexions sont fermés à la désactivation. Effacer ses données supprime ce qui n'a pas été confié, tâches planifiées comprises.")}</p>
      <div><button type="button" className="btn" onClick={onClose}>{tr("Fermer")}</button></div>
    </div>
  );
}

/** Logins connus : rôle, sessions, consommation sur 30 jours ; désactiver, exporter, effacer (RGPD). */
function UsersPanel() {
  const users = useLoad(listUsers);
  const [err, setErr] = useState("");
  const [done, setDone] = useState("");
  const [leaving, setLeaving] = useState<{ login: string; d: Departure } | null>(null);
  const rows = users.data?.users ?? [];
  return (
    <section className="panel form">
      <div className="card-title">{tr("Utilisateurs")}</div>
      <Err text={err || users.err} />
      {done && <p className="small" role="status">{done}</p>}
      {users.data && rows.length === 0 && <p className="muted small">{tr("Aucun login ne s'est encore connecté.")}</p>}
      {rows.length > 0 && (
        <div className="tbl-wrap">
          <table className="tbl tbl-cards">
            <thead>
              <tr>
                <th>{tr("Login")}</th>
                <th>{tr("Rôle")}</th>
                <th>{tr("Sessions")}</th>
                <th>{tr("Jetons (30 j)")}</th>
                <th>{tr("Vu")}</th>
                <th><span className="sr-only">{tr("Actions")}</span></th>
              </tr>
            </thead>
            <tbody>
              {rows.map((u) => (
                <UserRow key={u.login} u={u} others={rows.filter((o) => o.login !== u.login && !o.disabled).map((o) => o.login)} onChange={users.reload} setErr={setErr} setDone={setDone} onDeparture={(d) => setLeaving({ login: u.login, d })} />
              ))}
            </tbody>
          </table>
        </div>
      )}
      {leaving && <DeparturePanel login={leaving.login} d={leaving.d} onClose={() => setLeaving(null)} />}
    </section>
  );
}

/** Les dernières entrées du journal d'audit, la vérification de la chaîne et l'export JSON Lines. */
function AuditPanel() {
  const [actor, setActor] = useState("");
  const log = useLoad(() => listAudit({ actor: actor || undefined, limit: 50 }), [actor]);
  const [check, setCheck] = useState("");
  const [err, setErr] = useState("");
  const verify = async () => {
    setErr("");
    try {
      setCheck("");
      const c = await verifyAudit();
      if (c.broken_at === null) setCheck(tr("Chaîne intacte : {0} entrées vérifiées.", c.entries));
      else setErr(tr("Chaîne rompue à l'entrée #{0} : le journal a été modifié.", c.broken_at));
    } catch (e) {
      setErr(errorText(e));
    }
  };
  const rows = log.data?.entries ?? [];
  return (
    <section className="panel form">
      <div className="card-title">{tr("Journal d'audit")}</div>
      <Err text={err || log.err} />
      {log.data && !log.data.enabled && <p className="muted small">{tr("Le journal est désactivé (audit.enabled: false).")}</p>}
      <div className="row-actions">
        <input className="input" aria-label={tr("Filtrer par login")} placeholder={tr("Filtrer par login")} value={actor} onChange={(e) => setActor(e.target.value.trim())} style={{ maxWidth: 260 }} />
        <button type="button" className="btn" onClick={() => void verify()}>
          {tr("Vérifier la chaîne")}
        </button>
        <button type="button" className="btn" onClick={() => download("/api/audit/export", "neo-audit.jsonl").catch((e) => setErr(errorText(e)))}>
          {tr("Exporter (JSONL)")}
        </button>
      </div>
      {check && <div className="banner ok">{check}</div>}
      {rows.length > 0 ? (
        <div className="tbl-wrap">
          <table className="tbl">
            <thead>
              <tr>
                <th>{tr("Quand")}</th>
                <th>{tr("Qui")}</th>
                <th>{tr("Action")}</th>
                <th>{tr("Cible")}</th>
                <th>{tr("Issue")}</th>
              </tr>
            </thead>
            <tbody>
              {rows.map((e) => (
                <tr key={e.id}>
                  <td>{fmtTime(e.at)}</td>
                  <td>{e.actor || "—"}</td>
                  <td>
                    <code>{e.action}</code>
                  </td>
                  <td>{e.target || "—"}</td>
                  <td className={e.outcome === "ok" ? "t-ok" : e.outcome === "denied" || e.outcome === "error" ? "error" : undefined}>{e.outcome}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ) : (
        log.data && <p className="muted small">{tr("Aucune entrée.")}</p>
      )}
    </section>
  );
}

/** Copies locales de la base SQLite. */
function DbBackupPanel() {
  const b = useLoad(listDbBackups);
  const [err, setErr] = useState("");
  const [busy, setBusy] = useState(false);
  const d = b.data;
  const now = async () => {
    setBusy(true);
    setErr("");
    try {
      await dbBackupNow();
      b.reload();
    } catch (e) {
      setErr(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="panel form">
      <div className="card-title">{tr("Copies de la base")}</div>
      <Err text={err || b.err} />
      {d && (
        <>
          <div className="muted small">
            {d.enabled ? tr("Une copie toutes les {0} h, {1} gardées, dans", d.interval_h, d.keep) : tr("Copies périodiques désactivées (db_backup.enabled). Dossier :")} <code>{d.dir}</code>
          </div>
          {d.copies.length > 0 ? (
            <ul className="small" style={{ margin: 0, paddingLeft: 18 }}>
              {d.copies.slice(0, 10).map((c) => (
                <li key={c.name}>
                  <code>{c.name}</code> · {mib(c.bytes)}
                </li>
              ))}
            </ul>
          ) : (
            <p className="muted small">{tr("Aucune copie pour l'instant.")}</p>
          )}
          <div className="row-actions">
            <button type="button" className="btn primary" disabled={busy} onClick={() => void now()}>
              {tr("Copier la base maintenant")}
            </button>
          </div>
        </>
      )}
    </section>
  );
}

const VIEWS = ["overview", "identity", "budgets", "audit"] as const;
type View = (typeof VIEWS)[number];

/** Réglages › Organisation (administrateurs) : un écran par thème (vue d'ensemble, identité et SSO, plafonds, audit). */
export function OrganizationTab() {
  const [view, setView] = useState<View>("overview");
  const label: Record<View, string> = {
    overview: tr("Vue d'ensemble"),
    identity: txt(PANELS.identity.title),
    budgets: txt(PANELS.budgets.title),
    audit: txt(PANELS.audit.title),
  };
  const panel = (id: "identity" | "budgets" | "audit") => (
    <ConfigPanel title={txt(PANELS[id].title)} help={txt(PANELS[id].help)} match={PANELS[id].match} />
  );
  return (
    <div className="stack-lg">
      <div className="seg" role="tablist" aria-label={tr("Organisation")}>
        {VIEWS.map((v) => (
          <button key={v} type="button" role="tab" aria-selected={view === v} className={view === v ? "on" : ""} onClick={() => setView(v)}>
            {label[v]}
          </button>
        ))}
      </div>
      {view === "overview" && (
        <>
          <DeploymentPanel />
          <UsersPanel />
        </>
      )}
      {view === "identity" && panel("identity")}
      {view === "budgets" && panel("budgets")}
      {view === "audit" && (
        <>
          {panel("audit")}
          <AuditPanel />
          <DbBackupPanel />
        </>
      )}
    </div>
  );
}
