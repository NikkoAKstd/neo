"use client";

import { agentName } from "@/lib/agentName";
import { tr } from "@/lib/i18n";
import { useState } from "react";
import { useRouter } from "next/navigation";
import { Icon } from "./Icon";
import { useDialogs } from "./Dialogs";
import { createRoomFromWorkspace, ROOM_PICK_KEY, type Room } from "@/lib/rooms";
import { isManaged, updateProject, type Project } from "@/lib/projects";
import { errorText } from "@/lib/rpc";
import { useConv } from "@/lib/useConversation";
import {
  accessRows,
  deleteWorkspace,
  inviteToWorkspace,
  kickFromWorkspace,
  leaveWorkspace,
  roomSeats,
  type Mode,
  type SharedWorkspace,
} from "@/lib/workspaces";
import { Info } from "./Info";

const MODE_LABEL: Record<Mode, string> = { rw: tr("lecture et écriture"), ro: tr("lecture seule") };

/** « 1 agent » / « 3 agents » : un vrai pluriel, pas « agent(s) ». */
export const count = (n: number, one: string, many: string) => (n > 1 ? tr(many, n) : tr(one, n));

type Run = (fn: () => Promise<unknown>) => void;

/** Qui a la main sur les fichiers, et pourquoi : propriétaire, invités, et accès venus du partage d'un projet relié. */
function Access({
  w,
  me,
  profiles,
  busy,
  run,
}: {
  w: SharedWorkspace;
  me: string;
  profiles: string[];
  busy: boolean;
  run: Run;
}) {
  const owner = w.role === "owner";
  const [member, setMember] = useState("");
  const [mode, setMode] = useState<Mode>("ro");
  const rows = accessRows(w);
  const invitable = profiles.filter((p) => !rows.some((r) => r.profile === p));
  return (
    <section className="panel ws-sec">
      <h3>{tr("Qui a accès aux fichiers")} <Info about={tr("Qui a accès aux fichiers")}>{tr("Seules les invitations donnent accès aux fichiers : partager un projet ne fait que le montrer.")}</Info></h3>
      <ul className="rows">
        {rows.map((r) => (
          <li key={r.profile}>
            <span className="row-main">
              {agentName(r.profile)}{" "}
              <span className="muted small">
                {r.origin === "owner" && tr("propriétaire")}
                {r.origin === "invited" && `${MODE_LABEL[r.mode!]} · ${tr("invité")}`}
              </span>
              {r.mode === "rw" && (
                <span className="badge warn" title={tr("Peut lancer des commandes sous l'utilisateur du propriétaire : ne l'accordez qu'à un agent de confiance.")}>
                  {tr("peut lancer des commandes")}
                </span>
              )}
            </span>
            {owner && r.origin === "invited" && (
              <span className="row-end">
                <button className="btn" disabled={busy} onClick={() => run(() => kickFromWorkspace(me, w.name, r.profile))}>
                  {tr("Retirer")}
                </button>
              </span>
            )}
          </li>
        ))}
      </ul>
      {owner && invitable.length > 0 && (
        <form
          className="member-row"
          onSubmit={(e) => {
            e.preventDefault();
            if (member) run(() => inviteToWorkspace(me, w.name, member, mode).then(() => setMember("")));
          }}
        >
          <select className="input narrow" aria-label={tr("Agent à inviter")} value={member} onChange={(e) => setMember(e.target.value)}>
            <option value="">{tr("Inviter un agent…")}</option>
            {invitable.map((p) => (
              <option key={p}>{p}</option>
            ))}
          </select>
          <select className="input narrow" aria-label={tr("Droits")} value={mode} onChange={(e) => setMode(e.target.value as Mode)}>
            <option value="ro">{tr("lecture seule")}</option>
            <option value="rw">{tr("lecture et écriture")}</option>
          </select>
          <button className="btn" disabled={busy || !member}>
            {tr("Inviter")}
          </button>
        </form>
      )}
      {owner && mode === "rw" && invitable.length > 0 && (
        <div className="muted small">{tr("Il pourra lancer des commandes sous votre utilisateur.")}</div>
      )}
    </section>
  );
}

function LinkedProjects({ w, me, projects, busy, run }: { w: SharedWorkspace; me: string; projects: Project[]; busy: boolean; run: Run }) {
  const owner = w.role === "owner";
  const [pick, setPick] = useState("");
  const attached = projects.filter((p) => p.workspace === w.name);
  const attachable = projects.filter((p) => !p.shared && !p.isNoProject && p.workspace !== w.name);
  return (
    <section className="panel ws-sec">
      <h3>{tr("Projets dans cet espace")} <Info about={tr("Projets dans cet espace")}>{tr("Les conversations d'un projet de cet espace travaillent dans ses fichiers.")}</Info></h3>
      <ul className="rows">
        {attached.map((p) => (
          <li key={p.id}>
            <span className="row-main">
              {p.name}
              <span className="muted small">
                {p.shared ? tr("de {0}", p.owner_profile ?? "") : p.shared_with?.length ? tr("partagé avec {0}", p.shared_with.includes("*") ? tr("tous les agents") : p.shared_with.join(", ")) : tr("non partagé")}
                {p.folders[0] ? ` · ${p.folders[0].path}` : ""}
              </span>
            </span>
            {!p.shared && owner && !isManaged(p) && (
              <span className="row-end">
                <button className="btn" disabled={busy} onClick={() => run(() => updateProject(p.id, { workspace: "" }, me))}>
                  {tr("Retirer de l'espace")}
                </button>
              </span>
            )}
          </li>
        ))}
        {attached.length === 0 && <li className="list-empty">{tr("Aucun projet dans cet espace.")}</li>}
      </ul>
      {owner && attachable.length > 0 && (
        <form
          className="member-row"
          onSubmit={(e) => {
            e.preventDefault();
            if (pick) run(() => updateProject(pick, { workspace: w.name }, me).then(() => setPick("")));
          }}
        >
          <select className="input" aria-label={tr("Projet à ajouter")} value={pick} onChange={(e) => setPick(e.target.value)}>
            <option value="">{tr("Ajouter un projet…")}</option>
            {attachable.map((p) => (
              <option key={p.id} value={p.id}>
                {p.name}
                {p.workspace ? tr(" (actuellement : {0})", p.workspace) : ""}
              </option>
            ))}
          </select>
          <button className="btn" disabled={busy || !pick}>
            {tr("Ajouter")}
          </button>
        </form>
      )}
    </section>
  );
}

/**
 * Le détail d'un espace partagé : accès (avec l'origine de chacun), projets, salons. `embedded` : affiché sous la fiche
 * d'un projet de cet espace (pas d'en-tête, ni la liste des projets).
 */
export function WorkspaceDetail({
  w,
  me,
  profiles,
  projects,
  rooms,
  roomsOn,
  embedded,
  onChanged,
}: {
  w: SharedWorkspace;
  me: string;
  profiles: string[];
  projects: Project[];
  rooms: Room[];
  roomsOn: boolean;
  embedded?: boolean;
  onChanged: () => void;
}) {
  const router = useRouter();
  const conv = useConv();
  const { ask, confirm, dialogs } = useDialogs();
  const owner = w.role === "owner";
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");
  const run: Run = (fn) => {
    setBusy(true);
    setErr("");
    fn()
      .then(onChanged)
      .catch((e) => setErr(errorText(e)))
      .finally(() => setBusy(false));
  };
  const linked = rooms.filter((r) => r.workspace === w.name);
  const seats = roomSeats(w);
  const openRoom = (id: string) => {
    try {
      sessionStorage.setItem(ROOM_PICK_KEY, id);
    } catch {
      /* sans mémoire : le salon s'ouvre sur le premier de la liste */
    }
    router.push("/rooms/");
  };
  const newRoom = async () => {
    const n = await ask({
      title: tr("Nouveau salon dans « {0} »", w.name),
      help: tr("Les agents de cet espace (propriétaire et invités) y siègent d'emblée, et travaillent sur les mêmes fichiers."),
      label: tr("Nom du salon"),
      value: w.name,
      ok: tr("Créer le salon"),
    });
    if (!n) return;
    setBusy(true);
    setErr("");
    createRoomFromWorkspace(n, w.name, me)
      .then((r) => openRoom(r.room.room_id))
      .catch((e) => setErr(errorText(e)))
      .finally(() => setBusy(false));
  };
  const remove = async () => {
    const managed = projects.filter((p) => p.workspace === w.name && isManaged(p));
    const ok = await confirm({
      title: owner ? tr("Supprimer l'espace partagé « {0} » ?", w.name) : tr("Quitter l'espace partagé « {0} » ?", w.name),
      help: owner
        ? tr("Ses fichiers sont supprimés, définitivement. Ses salons restent, mais ne sont plus liés à un espace.") +
          (managed.length > 0 ? ` ${tr("Le projet « {0} », qui n'a pas de dossier d'hôte, est supprimé avec lui.", managed.map((p) => p.name).join(", "))}` : "")
        : tr("Vous n'aurez plus accès à ses fichiers."),
      ok: owner ? tr("Supprimer l'espace") : tr("Quitter"),
      danger: owner,
    });
    if (ok) run(() => (owner ? deleteWorkspace(me, w.name) : leaveWorkspace(me, w.name)));
  };
  return (
    <>
      {!embedded && (
        <header className="page-head">
          <div>
            <h1 className="page-title">
              <Icon name="folderOpen" size={20} /> {w.name}
            </h1>
            <div className="muted small">
              {tr("Espace partagé · propriétaire : {0}", w.owner)}
              {!owner && tr(" — vous : {0}", MODE_LABEL[w.role as Mode] ?? w.role)}
            </div>
          </div>
          <div className="card-actions">
            <button
              className="btn primary"
              disabled={busy}
              title={w.role === "ro" ? tr("L'espace partagé est en lecture seule pour vous : l'agent pourra lire, pas écrire.") : tr("Ouvre l'écran d'une nouvelle conversation qui travaille dans cet espace partagé")}
              onClick={() => {
                conv.startDraft({ profile: me, workspace: w.name });
                router.push("/");
              }}
            >
              <Icon name="plus" size={16} />{" "}{tr("Nouvelle conversation dans {0}", w.name)}
            </button>
          </div>
        </header>
      )}
      {err && <div className="inline-error" role="alert"><Icon name="alert" size={15} /><span>{err}</span></div>}
      <Access w={w} me={me} profiles={profiles} busy={busy} run={run} />
      {!embedded && <LinkedProjects w={w} me={me} projects={projects} busy={busy} run={run} />}
      <section className="panel ws-sec">
        <h3>{tr("Salons")} <Info about={tr("Salons")}>{tr("Les agents de cet espace se répondent par @handle et travaillent sur les mêmes fichiers.")}</Info></h3>
        <ul className="rows">
          {linked.map((r) => {
            const missing = seats.filter((s) => !r.members.some((m) => m.profile === s));
            return (
              <li key={r.room_id}>
                <button className="row-main" onClick={() => openRoom(r.room_id)}>
                  {r.name}
                  <span className="muted small">
                    {r.members.map((m) => `@${m.handle}`).join(" ")}
                    {missing.length > 0 && ` · ${tr("{0} n'y siège pas", missing.join(", "))}`}
                  </span>
                </button>
              </li>
            );
          })}
          {linked.length === 0 && <li className="list-empty">{tr("Aucun salon.")}</li>}
        </ul>
        <div>
          <button
            className="btn primary"
            disabled={busy || !roomsOn || seats.length > 12}
            title={!roomsOn ? tr("Les salons sont désactivés sur ce serveur") : seats.length > 12 ? tr("Un salon accueille 12 membres au plus") : undefined}
            onClick={() => void newRoom()}
          >
            <Icon name="rooms" size={16} />{" "}{tr("Créer un salon")}
          </button>
        </div>
      </section>
      <div className="ws-danger">
        <button className={`btn${owner ? " danger" : ""}`} disabled={busy} onClick={() => void remove()}>
          {owner ? tr("Supprimer l'espace « {0} » et ses fichiers", w.name) : tr("Quitter l'espace « {0} »", w.name)}
        </button>
      </div>
      {dialogs}
    </>
  );
}
