"use client";

import { useCallback, useEffect, useState } from "react";
import {
  codeEnvironments, codeIssues, codeText, deleteIssueWatch, forgeName, forgeOf, issueHook, pullLabel, pullWord, repoPath, saveIssueWatch,
  type CodeEnvironment, type IssueWatch, type IssueWatches,
} from "@/lib/code";
import { tr, trn } from "@/lib/i18n";
import { errorText } from "@/lib/rpc";
import { ago } from "@/lib/sessions";
import { getRole } from "@/lib/settings";
import { CodeDialog } from "./CodeDialogs";
import { RepoSearch } from "./CodeStart";
import { askConfirm } from "./Dialogs";
import { Icon } from "./Icon";
import { CopyLine } from "./JobHook";
import { Info } from "./Info";

const stateText = (state: IssueWatch["recent"][number]["state"], repo: string): string =>
  state === "refused" ? tr("Étiquette posée par une personne qui n'écrit pas dans le dépôt") : state === "pull" ? tr("{0} ouverte", pullWord(repo)) : tr("Session ouverte");

/** Les issues confiées à Neo : le bouton de l'accueil du mode Code, réservé aux administrateurs, et son dialogue. */
export function CodeIssues({ ready, onSession }: { ready: boolean; onSession: (id: string, title: string) => void }) {
  const [admin, setAdmin] = useState(false);
  const [data, setData] = useState<IssueWatches | null>(null);
  const [open, setOpen] = useState(false);
  const load = useCallback(() => codeIssues().then(setData), []);
  useEffect(() => {
    if (!ready) return;
    getRole().then(
      (r) => {
        if (r.role !== "admin") return;
        setAdmin(true);
        load().catch(() => undefined);
      },
      () => undefined,
    );
  }, [ready, load]);
  if (!admin || !data?.enabled) return null;
  const failing = data.watches.some((w) => w.error);
  return (
    <>
      <button type="button" className="code-issues" onClick={() => setOpen(true)}>
        <Icon name={failing ? "info" : "tag"} size={16} />
        <span className="code-row-main">
          <strong>{tr("Confier des issues à Neo")}</strong>
          {data.watches.length > 0 && <small>{trn(data.watches.length, "{0} dépôt surveillé", "{0} dépôts surveillés")}</small>}
        </span>
      </button>
      {open && <IssuesDialog data={data} reload={load} onClose={() => setOpen(false)} onSession={(id, t) => (setOpen(false), onSession(id, t))} />}
    </>
  );
}

function IssuesDialog({ data, reload, onClose, onSession }: { data: IssueWatches; reload: () => Promise<void>; onClose: () => void; onSession: (id: string, title: string) => void }) {
  const [edit, setEdit] = useState<IssueWatch | "new" | null>(data.watches.length ? null : "new");
  const [err, setErr] = useState("");
  useEffect(() => {
    const t = setInterval(() => {
      if (!document.hidden) void reload().catch(() => undefined);
    }, 10_000);
    return () => clearInterval(t);
  }, [reload]);
  return (
    <CodeDialog
      wide
      title={tr("Confier des issues à Neo")}
      about={tr("Quand une personne qui peut écrire dans le dépôt pose l'étiquette sur une issue ouverte, Neo ouvre une session de code, fait le travail sur une nouvelle branche, propose une PR (ou une MR) et la suit. Reposer l'étiquette relance une session.")}
      onClose={onClose}
    >
      {err && <p className="dlg-error" role="alert">{err}</p>}
      {data.watches.map((w) =>
        edit !== "new" && edit?.id === w.id ? (
          <WatchForm key={w.id} watch={w} onCancel={() => setEdit(null)} onSaved={() => (setEdit(null), void reload().catch((e) => setErr(errorText(e))))} />
        ) : (
          <WatchCard key={w.id} w={w} every={data.interval_s} hooks={data.hooks !== false} onEdit={() => setEdit(w)} onSession={onSession} reload={reload} onError={setErr} />
        ),
      )}
      {edit === "new" && (
        <WatchForm watch={null} onCancel={data.watches.length ? () => setEdit(null) : onClose} onSaved={() => (setEdit(null), void reload().catch((e) => setErr(errorText(e))))} />
      )}
      {edit !== "new" && (
        <div className="card-actions">
          <button type="button" className="btn" onClick={() => setEdit("new")}><Icon name="plus" size={14} /> {tr("Ajouter un dépôt")}</button>
          <button type="button" className="btn" data-first onClick={onClose}>{tr("Fermer")}</button>
        </div>
      )}
    </CodeDialog>
  );
}

function WatchCard({ w, every, hooks, onEdit, onSession, reload, onError }: {
  w: IssueWatch;
  every: number;
  hooks: boolean;
  onEdit: () => void;
  onSession: (id: string, title: string) => void;
  reload: () => Promise<void>;
  onError: (m: string) => void;
}) {
  const [secret, setSecret] = useState("");
  const [busy, setBusy] = useState(false);
  const name = repoPath(w.repo);
  const on = forgeName(w.repo);
  const lab = forgeOf(w.repo) === "gitlab";
  const act = (run: () => Promise<unknown>) => {
    setBusy(true);
    onError("");
    run()
      .then(reload)
      .catch((e) => onError(errorText(e)))
      .finally(() => setBusy(false));
  };
  const hook = (open: boolean) => act(() => issueHook(w.id, open).then((r) => setSecret(r.secret ?? "")));
  const remove = async () => {
    if (await askConfirm({ title: tr("Ne plus surveiller {0} ?", name), help: tr("Les sessions déjà ouvertes restent. Les nouvelles étiquettes n'ouvrent plus rien."), ok: tr("Ne plus surveiller"), danger: true })) act(() => deleteIssueWatch(w.id));
  };
  return (
    <section className="issue-watch" aria-label={name}>
      <header>
        <div className="iw-name">
          <Icon name="repo" size={15} />
          <strong>{name}</strong>
          {lab && <span className="tag">{on}</span>}
          <span className="tag">{w.label}</span>
        </div>
        <button type="button" className="icon-btn" disabled={busy} aria-label={tr("Modifier")} title={tr("Modifier")} onClick={onEdit}><Icon name="pencil" size={15} /></button>
        <button type="button" className="icon-btn" disabled={busy} aria-label={tr("Ne plus surveiller {0}", name)} title={tr("Ne plus surveiller")} onClick={() => void remove()}><Icon name="trash" size={15} /></button>
      </header>
      <p className="muted small">
        {w.auto ? tr("Neo pousse et ouvre la {0} sans demander.", pullWord(w.repo)) : tr("Une carte attend votre accord avant chaque envoi.")}{" "}
        {w.checked_at > 0 && tr("Vu {0}.", ago(w.checked_at))}
      </p>
      {w.error && <p className="error small" role="alert">{tr("Le dernier passage a échoué : {0}", codeText(w.error))}</p>}
      {w.recent.length > 0 ? (
        <ul className="issue-list">
          {w.recent.map((i) => {
            const pr = pullLabel(i.pr_url);
            const title = `#${i.number} ${i.title}`;
            return (
              <li key={i.number}>
                <a href={i.url} target="_blank" rel="noreferrer">{title}</a>
                <span className="issue-side">
                  <span className={i.state === "refused" ? "warn small" : "muted small"}>{stateText(i.state, w.repo)}{i.by && ` · ${i.by}`}</span>
                  {pr && <a className="tag" href={i.pr_url ?? undefined} target="_blank" rel="noreferrer">{pr}</a>}
                  {i.session_id && <button type="button" className="btn sm" onClick={() => onSession(i.session_id!, title)}>{tr("Ouvrir la session")}</button>}
                </span>
              </li>
            );
          })}
        </ul>
      ) : (
        <p className="muted small">{tr("Aucune issue avec l'étiquette « {0} ».", w.label)}</p>
      )}
      <details className="small" open={!!secret || undefined}>
        <summary>{w.hook ? tr("Prévenu tout de suite par {0} (webhook)", on) : tr("Être prévenu tout de suite par {0} (webhook)", on)}</summary>
        <div className="hook">
          <p className="muted">
            {lab ? tr("Dans le projet : Settings, Webhooks, Add new webhook.") : tr("Dans le dépôt : Settings, Webhooks, Add webhook.")}{" "}
            <Info about={tr("Prévenu tout de suite par {0} (webhook)", on)}>{lab ? tr("Sans webhook, Neo regarde GitLab toutes les {0} secondes. Avec, GitLab le prévient. Dans le projet : Settings, Webhooks, Add new webhook ; collez le secret dans « Secret token » ; événements Issues events, et pour le suivi des MR : Pipeline events, Comments, Merge request events.", every) : tr("Sans webhook, Neo regarde GitHub toutes les {0} secondes. Avec, GitHub le prévient. Dans le dépôt : Settings, Webhooks, Add webhook ; type de contenu application/json ; événements Issues, et pour le suivi des PR : Check runs, Issue comments, Pull request reviews.", every)}</Info>
          </p>
          {w.hook && <CopyLine label={tr("Adresse")} value={w.hook.startsWith("/") ? window.location.origin + w.hook : w.hook} />}
          {secret && (
            <>
              <CopyLine label={tr("Secret")} value={secret} />
              <div className="muted small">{tr("Copiez ce secret maintenant : il ne sera plus affiché.")}</div>
            </>
          )}
          <div className="card-actions">
            <button type="button" className="btn sm" disabled={busy || !hooks} title={hooks ? undefined : tr("Les webhooks entrants sont désactivés sur ce serveur (cron.hooks.enabled).")} onClick={() => hook(true)}>{w.hook ? tr("Renouveler le secret") : tr("Ouvrir une adresse")}</button>
            {w.hook && <button type="button" className="btn sm danger" disabled={busy} onClick={() => hook(false)}>{tr("Fermer l'adresse")}</button>}
          </div>
        </div>
      </details>
    </section>
  );
}

/** Surveiller un dépôt, ou changer comment. */
function WatchForm({ watch, onCancel, onSaved }: { watch: IssueWatch | null; onCancel: () => void; onSaved: () => void }) {
  const [repo, setRepo] = useState(watch?.repo ?? "");
  const [label, setLabel] = useState(watch?.label ?? "neo");
  const [branch, setBranch] = useState(watch?.branch ?? "");
  const [environment, setEnvironment] = useState(watch?.environment ?? "");
  const [auto, setAuto] = useState(watch?.auto ?? false);
  const [envs, setEnvs] = useState<CodeEnvironment[]>([]);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");
  useEffect(() => {
    codeEnvironments(watch?.profile).then(
      (l) => {
        setEnvs(l);
        setEnvironment((e) => (l.some((x) => x.id === e) ? e : (l[0]?.id ?? "")));
      },
      (e) => setErr(errorText(e)),
    );
  }, [watch?.profile]);
  const save = async () => {
    setBusy(true);
    setErr("");
    try {
      await saveIssueWatch({ repo, label: label.trim(), branch: branch.trim(), environment, auto }, watch?.profile);
      onSaved();
    } catch (e) {
      setErr(errorText(e));
      setBusy(false);
    }
  };
  return (
    <form
      className="issue-watch"
      onSubmit={(e) => {
        e.preventDefault();
        e.stopPropagation();
        void save();
      }}
    >
      {repo ? (
        <header>
          <Icon name="repo" size={15} />
          <strong>{repoPath(repo)}</strong>
          <span className="bar-spacer" />
          {!watch && <button type="button" className="btn sm" onClick={() => setRepo("")}>{tr("Changer de dépôt")}</button>}
        </header>
      ) : (
        <div className="env-field" role="group" aria-label={tr("Dépôt")}>
          <RepoSearch onPick={setRepo} />
        </div>
      )}
      {repo && (
        <>
          <div className="issue-fields">
            <label>
              {tr("Étiquette")}
              <input className="input" value={label} maxLength={50} required onChange={(e) => setLabel(e.target.value)} />
            </label>
            <label>
              {tr("Partir de la branche")}
              <input className="input mono" value={branch} placeholder={tr("par défaut")} spellCheck={false} autoCapitalize="none" onChange={(e) => setBranch(e.target.value)} />
            </label>
            <label>
              {tr("Environnement")}
              <select className="input" value={environment} onChange={(e) => setEnvironment(e.target.value)}>
                {envs.map((e) => <option key={e.id} value={e.id}>{e.name}</option>)}
              </select>
            </label>
          </div>
          <label className="check">
            <input type="checkbox" checked={auto} onChange={(e) => setAuto(e.target.checked)} /> {tr("Pousser, ouvrir la {0} et répondre sans me demander", pullWord(repo))}
          </label>
          <small className="muted">{auto ? tr("Pour ces issues seulement, avec votre compte {0}.", forgeName(repo)) : tr("Une carte attendra votre accord avant chaque envoi.")}</small>
        </>
      )}
      <div className="card-actions">
        {err && <span className="dlg-error" role="alert">{err}</span>}
        <button type="button" className="btn" onClick={onCancel}>{tr("Annuler")}</button>
        <button type="submit" className="btn primary" disabled={busy || !repo || !label.trim()}>{watch ? tr("Enregistrer") : tr("Surveiller ce dépôt")}</button>
      </div>
    </form>
  );
}
