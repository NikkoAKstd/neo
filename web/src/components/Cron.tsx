"use client";

import { serverSaid } from "@/lib/serverText";
import { tr } from "@/lib/i18n";
import { useRouter } from "next/navigation";
import { useCallback, useEffect, useState } from "react";
import { HttpError } from "@/lib/api";
import { useUnsaved, mayLeave } from "@/lib/useUnsaved";
import { readSchedule, writeSchedule, type Repeat, type ScheduleDraft } from "@/lib/scheduleBuilder";
import {
  createJob,
  deleteJob,
  cancelJobRun,
  cronInbox,
  markInboxRead,
  type Inbox,
  type InboxItem,
  deliveryTargets,
  jobAction,
  jobRuns,
  listJobs,
  updateJob,
  when,
  type CronJob,
  type CronRun,
  type Target,
  dayName,
  describeSchedule,
  foreignZone, zoneName,
  hasClockTime,
  localZone,
} from "@/lib/cron";
import { errorText } from "@/lib/rpc";
import { Icon } from "./Icon";
import { JobHook } from "./JobHook";
import { TaskOwner } from "./TaskOwner";
import { cronOwnerBase } from "@/lib/taskOwner";
import { Menu } from "./Menu";
import { useDialogs } from "./Dialogs";
import { providerErrorText } from "@/lib/conversation";
import { useConv, useConvState } from "@/lib/useConversation";
import { listWorkspaces, type SharedWorkspace } from "@/lib/workspaces";
import { Err, reveal } from "./settings/common";
import { Info } from "./Info";

/** Le serveur nomme ses trois destinations en anglais : on les montre dans la langue de l'interface. */
const TARGET_LABEL: Record<string, string> = {
  local: tr("Local (enregistrer seulement)"),
  origin: tr("Conversation d'origine"),
  new: tr("Nouvelle conversation (même dossier)"),
  slack: tr("Slack : message privé"),
};

/** Le résultat de la dernière exécution, dans la langue de l'interface. */
const LAST: Record<string, string> = { ok: tr("réussie"), failed: tr("échec"), error: tr("échec"), interrupted: tr("interrompue"), skipped: tr("sautée") };

/** Why a run was skipped: nothing went wrong, so it is not shown as an error. */
const skipped = (why: string) => (why === "the monitor's output did not change" ? tr("La sortie du contrôle n'a pas changé : aucun modèle n'a été appelé.") : serverSaid(why));

const STATE: Record<string, string> = { scheduled: tr("planifiée"), paused: tr("en pause"), completed: tr("terminée"), running: tr("en cours") };

const REPEATS: Array<{ id: Repeat; label: string }> = [
  { id: "minutes", label: tr("Toutes les x minutes") },
  { id: "hours", label: tr("Toutes les x heures") },
  { id: "daily", label: tr("Chaque jour") },
  { id: "weekly", label: tr("Certains jours de la semaine") },
  { id: "monthly", label: tr("Chaque mois") },
  { id: "once", label: tr("Une seule fois") },
  { id: "webhook", label: tr("À l'appel d'une adresse (webhook)") },
  { id: "advanced", label: tr("Avancé (cron)") },
];
const WEEK = [1, 2, 3, 4, 5, 6, 0];

/** La planification en champs ; « Avancé » garde l'écriture libre du serveur. */
function ScheduleFields({ d, set }: { d: ScheduleDraft; set: (p: Partial<ScheduleDraft>) => void }) {
  const clock = d.repeat === "daily" || d.repeat === "weekly" || d.repeat === "monthly";
  return (
    <fieldset className="sched">
      <legend>{tr("Quand")}</legend>
      <div className="sched-row">
        <select className="input narrow" aria-label={tr("Répétition")} value={d.repeat} onChange={(e) => set({ repeat: e.target.value as Repeat, ...(e.target.value === "advanced" ? { raw: writeSchedule(d) } : {}) })}>
          {REPEATS.map((r) => (
            <option key={r.id} value={r.id}>
              {r.label}
            </option>
          ))}
        </select>
        {(d.repeat === "minutes" || d.repeat === "hours") && (
          <label className="sched-in">
            <input className="input" type="number" min={1} max={999} aria-label={d.repeat === "minutes" ? tr("Nombre de minutes") : tr("Nombre d'heures")} value={d.n || ""} onChange={(e) => set({ n: Number(e.target.value) })} />
            {d.repeat === "minutes" ? tr("minutes") : tr("heures")}
          </label>
        )}
        {d.repeat === "monthly" && (
          <label className="sched-in">
            {tr("le")} <input className="input" type="number" min={1} max={31} aria-label={tr("Jour du mois")} value={d.monthDay || ""} onChange={(e) => set({ monthDay: Number(e.target.value) })} />
          </label>
        )}
        {clock && (
          <label className="sched-in">
            {tr("à")} <input className="input" type="time" aria-label={tr("Heure")} value={d.time} onChange={(e) => set({ time: e.target.value })} />
          </label>
        )}
        {d.repeat === "once" && <input className="input narrow" type="datetime-local" aria-label={tr("Date et heure")} value={d.at} onChange={(e) => set({ at: e.target.value })} />}
        {d.repeat === "advanced" && <input className="input narrow" aria-label={tr("Planification")} placeholder="0 9 * * 1-5" spellCheck={false} value={d.raw} onChange={(e) => set({ raw: e.target.value })} />}
      </div>
      {d.repeat === "weekly" && (
        <div className="chips" role="group" aria-label={tr("Jours de la semaine")}>
          {WEEK.map((x) => (
            <button key={x} type="button" className={`chip${d.days.includes(x) ? " on" : ""}`} aria-pressed={d.days.includes(x)} aria-label={dayName(x)} onClick={() => set({ days: d.days.includes(x) ? d.days.filter((y) => y !== x) : [...d.days, x] })}>
              {dayName(x, "short")}
            </button>
          ))}
        </div>
      )}
      {d.repeat === "monthly" && d.monthDay > 28 && <span className="muted small">{tr("Les mois qui n'ont pas de {0} sont sautés.", d.monthDay)}</span>}
      {d.repeat === "webhook" && <span className="muted small">{tr("Lancée par un service extérieur.")} <Info about={tr("Lancée par un service extérieur.")}>{tr("Pas d'horaire : un service extérieur appelle l'adresse de la tâche. Elle s'ouvre après l'enregistrement, dans le menu de la tâche.")}</Info></span>}
      {d.repeat === "advanced" && (
        <span className="muted small">
          {tr("Cron à 5 champs, par exemple")} <code>*/15 8-18 * * 1-5</code> <Info about={tr("Cron à 5 champs, par exemple")}>{tr("Dans l'ordre : minute, heure, jour du mois, mois, jour de la semaine.")}</Info>
        </span>
      )}
    </fieldset>
  );
}

function Editor({ job, targets, onDone, onCancel }: { job?: CronJob; targets: Target[]; onDone: () => void; onCancel: () => void }) {
  const [name, setName] = useState(job?.name ?? "");
  const [prompt, setPrompt] = useState(job?.prompt ?? "");
  const [timing, setWhen] = useState<ScheduleDraft>(() => readSchedule(job?.schedule_display ?? "0 9 * * *"));
  const schedule = writeSchedule(timing);
  // Inchangée, la planification n'est pas renvoyée : une tâche unique déjà passée resterait impossible à modifier.
  const moved = !job || schedule !== writeSchedule(readSchedule(job.schedule_display));
  const [deliver, setDeliver] = useState(job?.deliver ?? "local");
  const [workspace, setWorkspace] = useState(job?.workspace ?? "");
  const [workspaces, setWorkspaces] = useState<SharedWorkspace[]>([]);
  const [err, setErr] = useState("");
  const [busy, setBusy] = useState(false);
  // Une tâche déjà planifiée garde son fuseau, sauf si la personne demande le sien.
  const here = localZone();
  const other = job ? foreignZone(job.timezone, here) : "";
  const [mine, setMine] = useState(false);
  const past = timing.repeat === "once" && moved && timing.at !== "" && (!job || mine || !other) && new Date(timing.at).getTime() <= Date.now();
  useUnsaved(name !== (job?.name ?? "") || prompt !== (job?.prompt ?? "") || (!!job && moved));
  const zone = job && !mine ? job.timezone : here;
  // Les workspaces partagés du profil de la tâche : l'exécution y travaille (aucun dossier à déclarer dans tools.roots).
  useEffect(() => {
    listWorkspaces(job?.profile ?? "default")
      .then(setWorkspaces)
      .catch(() => setWorkspaces([]));
  }, [job?.profile]);
  return (
    <form
      className="panel form"
      onSubmit={(e) => {
        e.preventDefault();
        if (busy) return;
        setErr("");
        setBusy(true);
        const run = job
          ? updateJob(job.id, { name, prompt, ...(moved || mine ? { schedule } : {}), deliver, workspace, ...(mine ? { timezone: here } : {}) })
          : createJob({ name, prompt, schedule, deliver, ...(workspace ? { workspace } : {}), ...(here ? { timezone: here } : {}) });
        run.then(onDone).catch((x) => {
          setErr(x instanceof HttpError && x.status === 400 && /schedule/i.test(x.message) ? tr("Le serveur ne comprend pas cette planification. En mode avancé, écrivez un cron à 5 champs.") : errorText(x));
          setBusy(false);
        });
      }}
    >
      <label>
        {tr("Nom")}
        <input className="input" value={name} onChange={(e) => setName(e.target.value)} required />
      </label>
      <label>
        {tr("Consigne envoyée à l'assistant à chaque exécution")}
        <textarea className="input" rows={4} value={prompt} onChange={(e) => setPrompt(e.target.value)} required />
      </label>
      <ScheduleFields d={timing} set={(p) => setWhen((d) => ({ ...d, ...p }))} />
      {past ? (
        <div className="error small" role="alert">{tr("Cette date est déjà passée.")}</div>
      ) : (
        <div className="muted small" role="status">
          {schedule ? describeSchedule(schedule) : tr("Complétez la planification.")}
          {schedule && zone && hasClockTime(schedule) && <> · {tr("Heure de {0}.", zoneName(zone))}</>}
        </div>
      )}
      {other && hasClockTime(schedule) && (
        <label className="check">
          <input type="checkbox" checked={mine} onChange={(e) => setMine(e.target.checked)} /> {tr("Lire l'horaire dans mon fuseau ({0})", here)}
        </label>
      )}
      <label>
        {tr("Où envoyer le résultat")}
        <select className="input narrow" value={deliver} onChange={(e) => setDeliver(e.target.value)}>
          {targets.map((t) => (
            <option key={t.id} value={t.id}>
              {TARGET_LABEL[t.id] ?? (t.id.startsWith("slack:") ? tr("Slack : canal {0} (lu par tous ses membres)", t.id.slice(6)) : t.name)}
            </option>
          ))}
          {!targets.some((t) => t.id === deliver) && <option value={deliver}>{deliver}</option>}
        </select>
      </label>
      <label>
        {tr("Espace de travail")}
        <select className="input narrow" value={workspace} onChange={(e) => setWorkspace(e.target.value)}>
          <option value="">{tr("Espace privé de l'agent")}</option>
          {workspaces.map((w) => (
            <option key={w.name} value={w.name}>
              {tr("Espace partagé :")}{" "}{w.name}
            </option>
          ))}
          {workspace && !workspaces.some((w) => w.name === workspace) && <option value={workspace}>{tr("Espace partagé :")}{" "}{workspace}</option>}
        </select>
        <span className="muted small">
          {tr("L'agent doit en être membre.")} <Info about={tr("Espace partagé (facultatif)")}>{tr("Les fichiers et commandes de l'assistant pendant l'exécution agissent dans cet espace partagé (l'agent doit en être propriétaire ou membre). Aucun dossier à déclarer dans")}{" "}<code>tools.roots</code>.</Info>
        </span>
      </label>
      {job && job.owner !== undefined && !job.mine && (job.owner || !job.administers) && (
        <p className="muted small" role="status">{tr("Si vous modifiez la consigne, le modèle ou la destination, la tâche passe à votre nom.")}</p>
      )}
      {err && <div className="error small" style={{ whiteSpace: "pre-wrap" }}>{err}</div>}
      <div className="card-actions">
        <button className="btn primary" disabled={busy || !schedule || past}>{tr("Enregistrer")}</button>
        <button type="button" className="btn" onClick={onCancel}>
          {tr("Annuler")}
        </button>
      </div>
    </form>
  );
}

function Runs({ id, rev, onFail }: { id: string; rev: string; onFail: (e: unknown) => void }) {
  const conv = useConv();
  const router = useRouter();
  const [runs, setRuns] = useState<CronRun[] | null>(null);
  useEffect(() => {
    jobRuns(id).then(setRuns).catch((e) => (setRuns([]), onFail(e)));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [id, rev]);
  if (!runs) return <div className="muted small">{tr("Chargement…")}</div>;
  if (!runs.length) return <div className="muted small">{tr("Aucune exécution.")}</div>;
  return (
    <ul className="rows">
      {runs.map((r) => (
        <li key={r.id}>
          <button
            className="row-main"
            onClick={() =>
              void conv
                .resume(r.id, r.title ?? "")
                .then(() => router.push("/"))
                .catch(onFail)
            }
          >
            <span>{r.title || r.preview || r.id}</span>
            <span className="muted small">{r.message_count ?? 0}{" "}{tr("msg · voir la conversation")}</span>
          </button>
        </li>
      ))}
    </ul>
  );
}

const RUN_STATE: Record<string, string> = { succeeded: tr("réussie"), failed: tr("échec"), interrupted: tr("interrompue") };

/** Les résultats des exécutions : les non lus en tête de liste, « Répondre » reprend la conversation. */
function InboxList({ inbox, onChange, onFail }: { inbox: Inbox; onChange: () => void; onFail: (e: unknown) => void }) {
  const conv = useConv();
  const router = useRouter();
  const read = (id?: number) => void markInboxRead(id).then(onChange).catch(onFail);
  const reply = (i: InboxItem) => {
    if (i.unread) read(i.id);
    if (i.session_id)
      void conv
        .resume(i.session_id, i.job_name)
        .then(() => router.push("/"))
        .catch(onFail);
  };
  if (!inbox.items.length)
    return (
      <ul className="rows stack">
        <li className="list-empty">
          <strong>{tr("Aucun résultat")}</strong>
          <span>{tr("Le résultat de chaque exécution arrive ici.")}</span>
        </li>
      </ul>
    );
  return (
    <>
      {inbox.unread > 0 && (
        <div className="card-actions">
          <button className="btn" onClick={() => read()}>
            {tr("Tout marquer comme lu")}
          </button>
        </div>
      )}
      <ul className="rows stack">
        {inbox.items.map((i) => (
          <li key={i.id} className={`job inbox-item${i.unread ? " unread" : ""}`}>
            <div className="job-main">
              <div>
                {i.unread && <span className="inbox-dot" role="img" aria-label={tr("Non lu")} />}
                <b>{i.job_name}</b> <span className={`pill ${i.state}`}>{RUN_STATE[i.state] ?? i.state}</span>
              </div>
              <div className="muted small">{when(i.finished_at == null ? null : new Date(i.finished_at * 1000).toISOString())}</div>
              {i.error && <div className="error small">{providerErrorText(i.error)}</div>}
              {i.text && <div className="small clamp">{i.text.replace(/\*+|`|^#+\s*/gm, "")}</div>}
            </div>
            <div className="card-actions">
              {i.session_id && (
                <button className="btn" onClick={() => reply(i)}>
                  {tr("Répondre")}
                </button>
              )}
              {i.unread && (
                <button className="btn" onClick={() => read(i.id)}>
                  {tr("Marquer comme lu")}
                </button>
              )}
            </div>
          </li>
        ))}
      </ul>
    </>
  );
}

export function Cron() {
  const st = useConvState();
  const { confirm, dialogs } = useDialogs();
  // `null` : pas encore lues (à ne pas confondre avec « aucune »).
  const [jobs, setJobs] = useState<CronJob[] | null>(null);
  const [targets, setTargets] = useState<Target[]>([{ id: "local", name: tr("Local (enregistrer seulement)") }]);
  const [edit, setEdit] = useState<CronJob | "new" | null>(null);
  const [open, setOpen] = useState("");
  const [hook, setHook] = useState("");
  const [err, setErr] = useState("");
  const [note, setNote] = useState("");
  const [inbox, setInbox] = useState<Inbox>({ unread: 0, items: [] });
  // `null` : pas encore choisi, la boîte de réception s'ouvre d'elle-même s'il y a du non lu.
  const [chosen, setChosen] = useState<"inbox" | "jobs" | null>(null);
  const tab = chosen ?? "jobs";

  const loadInbox = useCallback(() => {
    cronInbox()
      .then((r) => {
        setInbox(r);
        // Décidé une seule fois : tout marquer comme lu ne doit pas faire changer d'onglet.
        setChosen((c) => c ?? (r.unread > 0 ? "inbox" : "jobs"));
      })
.catch(() => undefined);
  }, []);

  const refresh = useCallback(async () => {
    try {
      setJobs(await listJobs());
      setErr("");
    } catch (e) {
      setErr(errorText(e));
    }
  }, []);

  useEffect(() => {
    if (st.conn !== "open") return;
    void refresh();
    loadInbox();
    deliveryTargets().then(setTargets).catch(() => undefined);
  }, [st.conn, refresh, loadInbox]);
  // Une exécution lancée se suit ici : l'état et le résultat se relisent tant que la page est ouverte.
  const active = !!jobs?.some((j) => j.live_execution || j.state === "running");
  useEffect(() => {
    if (st.conn !== "open") return;
    const t = setInterval(() => {
      if (document.hidden) return;
      listJobs().then(setJobs).catch(() => undefined);
      loadInbox();
    }, active ? 3000 : 20_000);
    return () => clearInterval(t);
  }, [st.conn, active, loadInbox]);
  // Un compte rendu d'action s'efface de lui-même.
  useEffect(() => {
    if (!note) return;
    const t = setTimeout(() => setNote(""), 6000);
    return () => clearTimeout(t);
  }, [note]);
  const fail = (e: unknown) => setErr(errorText(e));

  const act = (fn: () => Promise<unknown>, done?: string) => (setNote(""), fn())
      .then(() => done && setNote(done))
      .then(refresh)
      .catch((e) => setErr(errorText(e)));

  return (
    <section className="page wide">
      <header className="page-head">
        <div>
          <h1>{tr("Tâches récurrentes")} <Info about={tr("Tâches récurrentes")}>{tr("Une consigne rejouée à heure fixe ou à l'appel d'une adresse ; chaque exécution est une session visible dans le chat.")}</Info></h1>
        </div>
        <button className="btn primary" onClick={() => edit !== "new" && void mayLeave().then((ok) => ok && setEdit("new"))}>
          <Icon name="plus" size={16} />
          {tr("Nouvelle récurrence")}
        </button>
      </header>
      <div className="seg" role="tablist" aria-label={tr("Tâches récurrentes")}>
        <button role="tab" aria-selected={tab === "jobs"} className={tab === "jobs" ? "on" : ""} onClick={() => setChosen("jobs")}>
          {tr("Tâches")}
        </button>
        <button role="tab" aria-selected={tab === "inbox"} className={tab === "inbox" ? "on" : ""} onClick={() => (setChosen("inbox"), loadInbox())}>
          {inbox.unread > 0 ? tr("Résultats ({0})", inbox.unread) : tr("Résultats")}
        </button>
      </div>
      <Err text={err} />
      {note && <div className="banner stuck" role="status">{note}</div>}
      {dialogs}
      {edit && (
        <div ref={reveal}>
        <Editor
          key={edit === "new" ? "new" : edit.id}
          onCancel={() => void mayLeave().then((ok) => ok && setEdit(null))}
          job={edit === "new" ? undefined : edit}
          targets={targets}
          onDone={() => {
            setEdit(null);
            // Ce qu'on vient d'enregistrer se voit, même si on lisait les résultats.
            setChosen("jobs");
            void refresh();
          }}
        />
        </div>
      )}
      {tab === "inbox" && <InboxList inbox={inbox} onChange={loadInbox} onFail={fail} />}
      {tab === "jobs" && (
      <>
      {jobs?.some((j) => j.administers && j.owner === null) && (
        <p className="banner">
          <span>{tr("Des tâches sont à l'équipe : donnez à chacune un propriétaire si elle travaille pour une personne.")}</span>
        </p>
      )}
      <ul className="rows stack">
        {(jobs ?? []).map((j) => (
          <li key={j.id} className="job">
            <div className="job-main">
              <div>
                <b>{j.name}</b> <span className={`pill ${j.state}`}>{STATE[j.state] ?? j.state}</span>
                {j.webhook && j.schedule_display !== "webhook" && <> <span className="pill">{tr("webhook")}</span></>}
              </div>
              <div className="muted small">
                <span title={j.schedule_display}>{describeSchedule(j.schedule_display)}{hasClockTime(j.schedule_display) && foreignZone(j.timezone) ? tr(" (heure de {0})", zoneName(foreignZone(j.timezone))) : ""}</span>{" "}{j.schedule_display !== "webhook" && <>{tr("· prochaine :")}{" "}{when(j.next_run_at)}{" "}</>}{tr("· dernière :")}{" "}{when(j.last_run_at)}
                {j.workspace ? tr(" · espace partagé : {0}", j.workspace) : ""}
                {j.last_status ? ` (${LAST[j.last_status] ?? j.last_status})` : ""}
              </div>
              {j.last_error && (j.last_status === "skipped" ? <div className="muted small">{skipped(j.last_error)}</div> : <div className="error small">{providerErrorText(serverSaid(j.last_error))}</div>)}
              {j.last_delivery_error && <div className="error small">{tr("Résultat non envoyé : {0}", serverSaid(j.last_delivery_error))}</div>}
              {j.prompt && <div className="muted small clamp">{j.prompt}</div>}
              <TaskOwner task={j} base={cronOwnerBase(j.id)} onChanged={() => void refresh()} />
              {j.schedule_display === "webhook" && j.webhook === false && hook !== j.id && (
                <div className="small">
                  <button className="link-btn" onClick={() => setHook(j.id)}>{tr("Ouvrir une adresse")}</button> {tr("pour que cette tâche puisse être déclenchée.")}
                </div>
              )}
              {hook === j.id && <JobHook job={j} onChange={() => void refresh()} />}
              {open === j.id && <Runs id={j.id} rev={`${j.last_run_at}:${!!j.live_execution}`} onFail={fail} />}
            </div>
            <div className="card-actions">
              <button className="btn" onClick={() => void act(() => jobAction(j.id, "trigger"), tr("« {0} » lancée.", j.name))}>
                {tr("Lancer")}
              </button>
              {j.enabled && j.state !== "completed" ? (
                <button className="btn" onClick={() => void act(() => jobAction(j.id, "pause"))}>
                  {tr("Pause")}
                </button>
              ) : (
                <button className="btn" onClick={() => void act(() => jobAction(j.id, "resume"))}>
                  {tr("Reprendre")}
                </button>
              )}
              <Menu
                label={tr("Autres actions pour {0}", j.name)}
                items={[
                  { label: open === j.id ? tr("Masquer les exécutions") : tr("Voir les exécutions"), icon: "clock", onSelect: () => setOpen(open === j.id ? "" : j.id) },
                  { label: hook === j.id ? tr("Masquer l'adresse") : tr("Adresse (webhook)"), icon: "globe", onSelect: () => setHook(hook === j.id ? "" : j.id) },
                  { label: tr("Modifier"), icon: "pencil", onSelect: () => void mayLeave().then((ok) => ok && setEdit(j)) },
                  ...(j.live_execution
                    ? [
                        {
                          label: tr("Arrêter l'exécution en cours"),
                          icon: "stop" as const,
                          onSelect: () =>
                            void act(
                              () => cancelJobRun(j.id).then((r) => setNote(r.cancelled ? tr("« {0} » interrompue.", j.name) : tr("Aucune exécution en cours."))),
                            ),
                        },
                      ]
                    : []),
                  { kind: "separator" },
                  {
                    label: tr("Supprimer"),
                    icon: "trash",
                    danger: true,
                    onSelect: () =>
                      void confirm({ title: tr("Supprimer « {0} » ?", j.name), help: tr("Elle ne s'exécutera plus. Les conversations de ses exécutions passées restent."), ok: tr("Supprimer"), danger: true }).then(
                        (ok) => void (ok && act(() => deleteJob(j.id).then(() => setEdit((e) => (e !== "new" && e?.id === j.id ? null : e))))),
                      ),
                  },
                ]}
              />
            </div>
          </li>
        ))}
        {!jobs && !err && <li className="muted pad">{tr("Chargement…")}</li>}
        {jobs?.length === 0 && !err && (
          <li className="list-empty">
            <strong>{tr("Aucune tâche récurrente")}</strong>
            <span>{tr("Une consigne rejouée à heure fixe.")}</span>
          </li>
        )}
      </ul>
      {jobs?.some((j) => j.scheduler_enabled === false) && (
        <p className="banner">
          <span>{tr("Planificateur arrêté : aucune tâche ne part seule.")} <Info about={tr("Planificateur arrêté : aucune tâche ne part seule.")}>{tr("Mettez")}{" "}<code>cron.enabled: true</code>{" "}{tr("dans config.yaml puis redémarrez. « Lancer » fonctionne quand même.")}</Info></span>
        </p>
      )}
      </>
      )}
    </section>
  );
}
