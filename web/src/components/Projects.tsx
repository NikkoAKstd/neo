"use client";

import { askConfirm } from "./Dialogs";
import { agentName } from "@/lib/agentName";
import { TAB_GONE_EVENT } from "@/lib/sessionTabs";
import { tr } from "@/lib/i18n";
import { useRouter } from "next/navigation";
import { useCallback, useEffect, useRef, useState } from "react";
import { projectFiles } from "@/lib/documents";
import { listDir } from "@/lib/files";
import {
  asSessionRow,
  createProject,
  deleteProject,
  listProfiles,
  moveSession,
  parseFolders,
  isManaged,
  projectCwd,
  projectDraft,
  workspaceSlug,
  projectSessions,
  projectTree,
  shareProject,
  updateProject,
  PROJECT_COLORS,
  projectColor,
  type ProfileInfo,
  type Project,
  type ProjectSession,
} from "@/lib/projects";
import { ago, deleteSession, sessionLabel } from "@/lib/sessions";
import { errorText } from "@/lib/rpc";
import { useMobileRef } from "@/lib/useMobile";
import { useUrlSelection } from "@/lib/urlSelection";
import { Icon } from "./Icon";
import { useConv, useConvState } from "@/lib/useConversation";
import { Menu } from "./Menu";
import { capabilities, listRooms, type Room } from "@/lib/rooms";
import { applyFileAccess, createWorkspace, deleteWorkspace, listWorkspaces, WORKSPACE_NAME, WS_PREFIX, wsId, type FileAccess, type SharedWorkspace } from "@/lib/workspaces";
import { useDialogs } from "./Dialogs";
import { count, WorkspaceDetail } from "./Workspaces";
import { ProjectDocuments } from "./ProjectDocuments";
import { reveal } from "./settings/common";
import { Info } from "./Info";

/** Demande le nom d'un nouvel espace partagé : même format que le serveur, vérifié pendant la saisie. */
export const askWorkspaceName = (ask: ReturnType<typeof useDialogs>["ask"]) =>
  ask({
    title: tr("Nouvel espace partagé"),
    help: tr("Un dossier de travail commun à plusieurs agents. Vous en êtes le propriétaire ; vous y invitez ensuite les autres agents."),
    label: tr("Nom (a-z, 0-9, _ et -, 32 caractères au plus)"),
    ok: tr("Créer l'espace"),
    check: (v) => (WORKSPACE_NAME.test(v.trim().toLowerCase()) ? "" : tr("Lettres minuscules, chiffres, _ et -, 32 caractères au plus.")),
  }).then((n) => (n ? n.trim().toLowerCase() : null));

function Editor({
  initial,
  workspaces,
  onCreateWorkspace,
  onSave,
  onCancel,
}: {
  initial?: Project;
  /** Workspaces partagés dont le propriétaire du projet est l'owner (les seuls rattachables). */
  workspaces: string[];
  onCreateWorkspace: (name: string) => Promise<void>;
  /** `workspace` : le nom choisi, ou "" pour détacher. `managed` : à la création d'un projet géré, le nom de son espace. */
  onSave: (name: string, folders: string[], workspace: string, managed?: string) => Promise<void>;
  onCancel: () => void;
}) {
  const [name, setName] = useState(initial?.name ?? "");
  const [folders, setFolders] = useState(initial?.folders.map((f) => f.path).join("\n") ?? "");
  const [workspace, setWorkspace] = useState(initial?.workspace ?? "");
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");
  const { ask, dialogs } = useDialogs();
  // Source du dossier, choisie à la création : un dossier de l'hôte, ou un dossier géré par Neo (un espace partagé).
  const [kind, setKind] = useState<"host" | "managed">("host");
  const [wsName, setWsName] = useState("");
  const [wsTouched, setWsTouched] = useState(false);
  const managedEdit = !!initial && isManaged(initial);
  const managedNew = !initial && kind === "managed";
  const wsValue = wsTouched ? wsName : workspaceSlug(name);
  const wsOk = WORKSPACE_NAME.test(wsValue);
  const relative = managedNew || managedEdit ? undefined : parseFolders(folders).find((f) => !/^(\/|~(\/|$))/.test(f));
  return (
    <form
      className="panel form"
      onSubmit={(e) => {
        e.preventDefault();
        if (busy) return;
        if (relative) return setErr(tr("« {0} » n'est pas un chemin absolu : il commence par / (ou ~/).", relative));
        setBusy(true);
        setErr("");
        onSave(name.trim(), managedNew || managedEdit ? [] : parseFolders(folders), managedNew || managedEdit ? "" : workspace, managedNew ? wsValue : undefined)
          .catch((x) => setErr(errorText(x)))
          .finally(() => setBusy(false));
      }}
    >
      {!initial && (
        <fieldset className="kind-pick">
          <legend>{tr("Où vivent les fichiers du projet ?")}</legend>
          <label className="check">
            <input type="radio" name="kind" checked={kind === "host"} onChange={() => setKind("host")} />{" "}
            <span>
              <b>{tr("Un dossier de l'hôte")}</b> <span className="muted small">{tr("déjà sur le serveur")}</span>
            </span>
          </label>
          <label className="check">
            <input type="radio" name="kind" checked={kind === "managed"} onChange={() => setKind("managed")} />{" "}
            <span>
              <b>{tr("Un dossier géré par Neo")}</b> <span className="muted small">{tr("créé pour le projet, partageable")}</span>
            </span>
          </label>
        </fieldset>
      )}
      <label>
        {tr("Nom")}
        <input className="input" value={name} onChange={(e) => setName(e.target.value)} required maxLength={120} />
      </label>
      {managedNew && (
        <label>
          {tr("Nom du dossier (a-z, 0-9, _ et -, 32 caractères au plus)")}
          <input
            className="input"
            value={wsValue}
            maxLength={32}
            aria-invalid={wsValue !== "" && !wsOk ? true : undefined}
            onChange={(e) => {
              setWsTouched(true);
              setWsName(e.target.value.toLowerCase());
            }}
          />
          <span className="muted small">{tr("Unique sur le serveur.")}</span>
        </label>
      )}
      {managedEdit && (
        <p className="muted small">
          {tr("Dossier géré par Neo : « {0} »", initial?.workspace ?? "")}
        </p>
      )}
      {!managedNew && !managedEdit && (
      <>
      <label>
        {tr("Dossiers de l'hôte (un par ligne, chemins absolus)")}
        <textarea
          className="input"
          rows={3}
          value={folders}
          placeholder="/home/neo/projets/mon-depot"
          onChange={(e) => setFolders(e.target.value)}
        />
      </label>
      <label>
        {tr("Espace partagé (facultatif)")}
        <select className="input" value={workspace} onChange={(e) => setWorkspace(e.target.value)}>
          <option value="">{tr("Aucun : chaque agent garde son espace")}</option>
          {[...new Set([...workspaces, ...(workspace ? [workspace] : [])])].map((w) => (
            <option key={w} value={w}>
              {w}
            </option>
          ))}
        </select>
      </label>
      <div>
        <button
          type="button"
          className="btn"
          disabled={busy}
          onClick={() =>
            void askWorkspaceName(ask).then((n) => {
              if (!n) return;
              setBusy(true);
              setErr("");
              onCreateWorkspace(n)
                .then(() => setWorkspace(n))
                .catch((x) => setErr(errorText(x)))
                .finally(() => setBusy(false));
            })
          }
        >
          <Icon name="plus" size={16} />
          {tr("Nouvel espace partagé")}
        </button>{" "}
        <Info about={tr("Espace partagé (facultatif)")}>
        {tr("Une session appartient au projet dont un dossier contient son dossier de travail. Les dossiers ne donnent aucun accès : les racines déclarées dans")}{" "}<code>tools.roots</code>{" "}{tr("décident toujours.")}
{" "}
        {tr("Avec un espace partagé, les sessions rangées dans ce projet travaillent dans ses fichiers. Qui d'autre y a accès (lecture seule ou lecture et écriture) se règle agent par agent, dans « Partager » ou dans la fiche du projet.")}
        </Info>
      </div>
      </>
      )}
      {managedNew && (
        <p className="muted small">
          {tr("Vous en êtes le propriétaire.")}{" "}
          <Info about={tr("Un dossier géré par Neo")}>{tr("Les conversations du projet travaillent dans ce dossier ; vous en êtes le propriétaire. Qui d'autre y a accès (lecture seule ou lecture et écriture) se règle ensuite, agent par agent, dans « Partager ».")}</Info>
        </p>
      )}
      {err && <div className="error small">{err}</div>}
      <div className="card-actions">
        <button className="btn primary" disabled={busy || !name.trim() || (managedNew && !wsOk)}>
          {tr("Enregistrer")}
        </button>
        <button type="button" className="btn" onClick={onCancel}>
          {tr("Annuler")}
        </button>
      </div>
      {dialogs}
    </form>
  );
}

const FILE_ACCESS: Array<{ value: FileAccess; label: string }> = [
  { value: "", label: tr("Pas d'accès aux fichiers") },
  { value: "ro", label: tr("Lecture seule") },
  { value: "rw", label: tr("Lecture et écriture") },
];

function Share({ project, onDone }: { project: Project; onDone: () => void }) {
  const [profiles, setProfiles] = useState<ProfileInfo[]>([]);
  const [chosen, setChosen] = useState<string[]>(project.shared_with ?? []);
  const [ws, setWs] = useState<SharedWorkspace | null>(null);
  // Droit voulu sur les fichiers de l'espace, par agent (l'invitation est le seul accès, jamais déduit du partage).
  const [files, setFiles] = useState<Record<string, FileAccess>>({});
  const [err, setErr] = useState("");
  const [busy, setBusy] = useState(false);
  const owner = project.owner_profile;
  useEffect(() => {
    listProfiles().then(setProfiles).catch((e) => setErr(errorText(e)));
  }, []);
  useEffect(() => {
    if (!project.workspace) return;
    listWorkspaces(owner ?? "default")
      .then((l) => {
        const w = l.find((x) => x.name === project.workspace && x.owner === (owner ?? "default")) ?? null;
        setWs(w);
        setFiles(Object.fromEntries((w?.members ?? []).map((m) => [m.profile, m.mode])));
      })
      .catch((e) => setErr(errorText(e)));
  }, [project.workspace, owner]);
  const all = chosen.includes("*");
  const others = profiles.filter((p) => p.name !== owner);
  return (
    <div className="panel form">
      <div className="card-title">{tr("Partager «")}{" "}{project.name} » <Info>{tr("Les agents choisis voient le projet (lecture seule) et y rangent leurs propres sessions ; ni les sessions ni les fichiers ne sont partagés.")}</Info></div>
      <label className="check">
        <input type="checkbox" checked={all} onChange={(e) => setChosen(e.target.checked ? ["*"] : [])} />{" "}{tr("Tous les agents")}
      </label>
      {!all &&
        others.map((p) => (
          <label key={p.name} className="check">
            <input
              type="checkbox"
              checked={chosen.includes(p.name)}
              onChange={(e) => setChosen(e.target.checked ? [...chosen, p.name] : chosen.filter((x) => x !== p.name))}
            />{" "}
            {agentName(p.name, p.display_name)}
          </label>
        ))}
      {!all && others.length === 0 && <div className="muted small">{tr("Aucun autre agent.")}</div>}
      {ws && (
        <>
          <div className="card-title">{tr("Fichiers de l'espace « {0} »", ws.name)} <Info>{tr("Le droit sur les fichiers se donne agent par agent, et il est indépendant du partage ci-dessus. En lecture et écriture, l'agent peut lancer des commandes sous votre utilisateur : ne l'accordez qu'à un agent de confiance.")}</Info></div>
          {others.map((p) => (
            <label key={p.name} className="member-row">
              <span className="grow">{agentName(p.name, p.display_name)}</span>
              <select className="input narrow" aria-label={tr("Droit de {0} sur les fichiers", p.name)} value={files[p.name] ?? ""} onChange={(e) => setFiles({ ...files, [p.name]: e.target.value as FileAccess })}>
                {FILE_ACCESS.map((o) => (
                  <option key={o.value} value={o.value}>
                    {o.label}
                  </option>
                ))}
              </select>
            </label>
          ))}
        </>
      )}
      {err && <div className="error small">{err}</div>}
      <div className="card-actions">
        <button
          className="btn primary"
          disabled={busy}
          onClick={() => {
            setBusy(true);
            setErr("");
            shareProject(project.id, chosen, owner)
              .then(() => (ws ? applyFileAccess(owner ?? "default", ws, files) : undefined))
              .then(onDone)
              .catch((e) => setErr(errorText(e)))
              .finally(() => setBusy(false));
          }}
        >
          {tr("Enregistrer")}
        </button>
        <button className="btn" onClick={onDone}>
          {tr("Annuler")}
        </button>
      </div>
    </div>
  );
}

export function Projects() {
  const conv = useConv();
  const st = useConvState();
  const router = useRouter();
  const [projects, setProjects] = useState<Project[]>([]);
  const [selected, setSelected] = useState<string>("");
  useUrlSelection(selected, setSelected);
  // `null` : celles du projet choisi ne sont pas encore lues.
  const [sessions, setSessions] = useState<ProjectSession[] | null>(null);
  const [gone, setGone] = useState<string[]>([]);
  const [mode, setMode] = useState<"" | "new" | "edit" | "share">("");
  const [workspaces, setWorkspaces] = useState<string[]>([]);
  // Tous les espaces partagés du profil (owner ou membre), pour la fiche des projets et les « espaces sans projet ».
  const [allWs, setAllWs] = useState<SharedWorkspace[]>([]);
  const [rooms, setRooms] = useState<Room[]>([]);
  const [roomsOn, setRoomsOn] = useState(false);
  const { ask, confirm, dialogs } = useDialogs();
  const mobile = useMobileRef();
  const [err, setErr] = useState("");
  // Les projets sont propres à un profil : sans choix, on ne voit que ceux du profil par défaut.
  const [profiles, setProfiles] = useState<ProfileInfo[]>([]);
  const [profile, setProfile] = useState<string>("");

  useEffect(() => {
    listProfiles()
      .then((l) => {
        setProfiles(l);
        setProfile((cur) => cur || l.find((p) => p.is_default)?.name || "");
      })
      .catch(() => undefined);
  }, []);

  // Workspaces rattachables : ceux dont le profil de ces projets est l'owner.
  const loadWorkspaces = useCallback(async () => {
    try {
      const [l, r] = await Promise.all([listWorkspaces(profile || "default"), listRooms().catch(() => [] as Room[])]);
      setAllWs(l);
      setRooms(r);
      setWorkspaces(l.filter((w) => w.role === "owner").map((w) => w.name));
    } catch {
      setAllWs([]);
      setWorkspaces([]);
    }
  }, [profile]);
  useEffect(() => {
    if (st.conn !== "open") return;
    void loadWorkspaces();
    capabilities()
      .then((c) => setRoomsOn(c.driver))
      .catch(() => undefined);
  }, [st.conn, loadWorkspaces]);

  const refresh = useCallback(async () => {
    try {
      const tree = await projectTree(profile || undefined);
      setProjects(tree);
      setSelected((cur) => (tree.some((p) => p.id === cur) || cur.startsWith(WS_PREFIX) ? cur : mobile.current ? "" : (tree[0]?.id ?? "")));
      setErr("");
    } catch (e) {
      setErr(errorText(e));
    }
  }, [profile]);

  useEffect(() => {
    if (st.conn === "open") void refresh();
  }, [st.conn, refresh]);

  // `?id=ws:<nom>` (anciennes adresses, palette, salons) : le projet de cet espace s'il y en a un, sinon l'espace lui-même.
  useEffect(() => {
    if (!selected.startsWith(WS_PREFIX)) return;
    const name = selected.slice(WS_PREFIX.length);
    const p = projects.find((x) => x.workspace === name && !x.isNoProject);
    if (p) setSelected(p.id);
  }, [selected, projects]);

  const current = projects.find((p) => p.id === selected);
  const currentWs = selected.startsWith(WS_PREFIX) ? allWs.find((w) => w.name === selected.slice(WS_PREFIX.length)) : undefined;
  const projWs = current?.workspace ? allWs.find((w) => w.name === current.workspace) : undefined;
  const orphans = allWs.filter((w) => !projects.some((p) => p.workspace === w.name));
  const profileNames = profiles.map((p) => p.name);

  const shownProject = useRef("");
  useEffect(() => {
    if (shownProject.current !== (current?.id ?? "")) setSessions(null);
    shownProject.current = current?.id ?? "";
    if (!current) return;
    let live = true;
    projectSessions(current.id, profile || undefined)
      .then((s) => live && setSessions(s))
      .catch((e) => live && setErr(errorText(e)));
    return () => {
      live = false;
    };
  }, [current?.id, current?.session_count, profile]); // eslint-disable-line react-hooks/exhaustive-deps

  // Un dossier sous une racine déclarée se vérifie : a-t-il été supprimé, ou mal écrit ?
  const rooted = JSON.stringify(Object.entries(current?.folder_roots ?? {}).filter(([, v]) => v));
  useEffect(() => {
    setGone([]);
    let live = true;
    for (const [path, virtual] of JSON.parse(rooted) as Array<[string, string]>)
      listDir(virtual)
        .then((r) => live && r.error === "ENOENT" && setGone((g) => [...g, path]))
        .catch(() => undefined);
    return () => {
      live = false;
    };
  }, [rooted]);
  const outside = (current?.folders ?? []).filter((f) => current?.folder_roots && current.folder_roots[f.path] === null).map((f) => f.path);

  const open = (s: ProjectSession) => {
    void conv
      .resume(s.id, sessionLabel(asSessionRow(s)))
      .then(() => router.push("/"))
      .catch((e) => setErr(errorText(e)));
  };
  const startHere = (p: Project) => {
    if (isManaged(p)) {
      // Pas de dossier d'hôte : la conversation s'ouvre dans l'espace du projet (elle lui appartiendra par là).
      conv.startDraft({ profile: profile || undefined, ...projectDraft(p) });
      return router.push("/");
    }
    const cwd = projectCwd(p);
    if (!cwd) return setErr(tr("Ce projet n'a pas de dossier : ajoutez-en un pour y ranger des conversations."));
    void conv
      .create(profile || undefined, cwd)
      .then(() => router.push("/"))
      .catch((e) => setErr(errorText(e)));
  };
  const act = (fn: () => Promise<unknown>) =>
    fn()
      .then(refresh)
      .catch((e) => setErr(errorText(e)));

  const targets = projects.filter((p) => !p.isNoProject && !p.read_only && p.path);

  // Sur téléphone : la liste, puis le projet (ou son formulaire) à tout l'écran, avec un lien retour.
  const view = mode !== "" || current || currentWs ? "detail" : "list";

  return (
    <div className="organise">
    <div className={`page-layout split ${view}`}>
      <aside className="side-list" aria-label={tr("Projets")}>
        <div className="side-head stack-sm">
          <h1 className="side-title">{tr("Projets")}</h1>
          {profiles.length > 1 && (
            <select
              className="input"
              aria-label={tr("Agent")}
              value={profile}
              onChange={(e) => {
                setProfile(e.target.value);
                setSelected("");
                setMode("");
              }}
            >
              {profiles.map((p) => (
                <option key={p.name} value={p.name}>
                  {tr("Agent :")}{" "}{agentName(p.name, p.display_name)}
                </option>
              ))}
            </select>
          )}
          <button className="btn primary wide" onClick={() => setMode("new")}>
            <Icon name="plus" size={16} />
            {tr("Nouveau projet")}
          </button>
          <button
            type="button"
            className="btn ghost wide"
            data-tour="new-space"
            onClick={() =>
              void askWorkspaceName(ask).then((n) => {
                if (!n) return;
                createWorkspace(profile || "default", n)
                  .then(async () => {
                    setMode("");
                    setSelected(wsId(n));
                    await loadWorkspaces();
                  })
                  .catch((e) => setErr(errorText(e)));
              })
            }
          >
            <Icon name="folderOpen" size={16} />
            {tr("Nouvel espace partagé")}
          </button>
        </div>
        <ul className="sessions">
          {projects.map((p) => (
            <li key={p.id} className={p.id === selected ? "current" : ""}>
              <button
                className="session-pick"
                onClick={() => {
                  setSelected(p.id);
                  setMode("");
                }}
              >
                <span className="session-title" style={{ paddingRight: 0 }}>
                  {p.icon ? <span className="proj-emoji">{p.icon}</span> : <Icon name={p.isNoProject ? "home" : "folder"} size={16} />}
                  {projectColor(p) && <span className="proj-dot" style={{ background: projectColor(p) }} aria-hidden="true" />}
                  <span className="grow">{p.isNoProject ? tr("Sans projet") : p.name}</span>
                  {p.shared && <span className="badge">{tr("Partagé")}</span>}
                </span>
                <span className="muted small">
                  {p.session_count}{" "}{tr("conversation")}{p.session_count > 1 ? "s" : ""}
                  {p.shared ? tr(" · de {0}", p.owner_profile ?? "") : ""}
                </span>
              </button>
            </li>
          ))}
          {projects.length === 0 && orphans.length === 0 && !err && <li className="list-empty">{tr("Aucun projet pour le moment.")}</li>}
          {orphans.length > 0 && <li className="side-label muted small">{tr("Espaces partagés sans projet")}</li>}
          {orphans.map((w) => (
            <li key={wsId(w.name)} className={wsId(w.name) === selected ? "current" : ""}>
              <button
                className="session-pick"
                onClick={() => {
                  setSelected(wsId(w.name));
                  setMode("");
                }}
              >
                <span className="session-title" style={{ paddingRight: 0 }}>
                  <Icon name="folderOpen" size={16} />
                  <span className="grow">{w.name}</span>
                  {w.role !== "owner" && <span className="badge">{w.role}</span>}
                </span>
                <span className="muted small">
                  {count(w.members.length + 1, "{0} agent", "{0} agents")} · {count(rooms.filter((r) => r.workspace === w.name).length, "{0} salon", "{0} salons")}
                </span>
              </button>
            </li>
          ))}
        </ul>
      </aside>

      <section className="page">
        <button
          type="button"
          className="btn ghost back-link"
          onClick={() => {
            setSelected("");
            setMode("");
          }}
        >
          <Icon name="chevronRight" size={14} className="flip" />{" "}{tr("Projets")}
        </button>
        {err && (
          <div className="inline-error" role="alert">
            <Icon name="alert" size={15} />
            <span>{err}</span>
          </div>
        )}
        {mode === "new" && (
          <div ref={reveal}>
          <Editor
            workspaces={workspaces}
            onCreateWorkspace={async (n) => {
              await createWorkspace(profile || "default", n);
              await loadWorkspaces();
            }}
            onCancel={() => setMode("")}
            onSave={async (name, folders, workspace, managed) => {
              let r: Awaited<ReturnType<typeof createProject>>;
              if (managed) {
                // Projet géré : l'espace d'abord, puis le projet qui s'y relie ; si le projet échoue, l'espace n'est pas laissé orphelin.
                await createWorkspace(profile || "default", managed);
                try {
                  r = await createProject(name, [], profile || undefined, managed);
                } catch (e) {
                  await deleteWorkspace(profile || "default", managed).catch(() => undefined);
                  throw e;
                }
                await loadWorkspaces();
              } else {
                r = await createProject(name, folders, profile || undefined);
                if (workspace)
                  try {
                    await updateProject(r.project.id, { workspace }, profile || undefined);
                  } catch (e) {
                    // Tout ou rien : sinon, réessayer créerait un deuxième projet du même nom.
                    await deleteProject(r.project.id, profile || undefined).catch(() => undefined);
                    throw e;
                  }
              }
              setMode("");
              setSelected(r.project.id);
              await refresh();
            }}
          />
          </div>
        )}
        {mode === "edit" && current && (
          <Editor
            initial={current}
            workspaces={workspaces}
            onCreateWorkspace={async (n) => {
              await createWorkspace(profile || "default", n);
              await loadWorkspaces();
            }}
            onCancel={() => setMode("")}
            onSave={async (name, folders, workspace) => {
              // Un projet géré n'a ni dossier ni espace à changer ici : seulement son nom.
              if (isManaged(current)) await updateProject(current.id, { name }, profile || undefined);
              else await updateProject(current.id, { name, folders, ...(folders[0] ? { primary_path: folders[0] } : {}), workspace }, profile || undefined);
              setMode("");
              await refresh();
            }}
          />
        )}
        {mode === "share" && current && (
          <Share
            project={current}
            onDone={() => {
              setMode("");
              void refresh();
            }}
          />
        )}

        {current && (mode === "") && (
          <>
            <header className="page-head">
              <div>
                <h1 className="page-title">
                  {current.icon ? <span className="proj-emoji">{current.icon}</span> : <Icon name={current.isNoProject ? "home" : "folder"} size={20} />}
                  {current.isNoProject ? tr("Sans projet") : current.name}
                </h1>
                {!current.isNoProject && !current.shared && !current.read_only && (
                  <details className="proj-color-pick" data-tour="proj-colors" key={current.id}>
                    <summary>
                      <span className="proj-dot-lg" style={{ background: projectColor(current) || "transparent" }} aria-hidden="true" />
                      {projectColor(current) ? tr("Couleur du projet") : tr("Choisir une couleur")}
                    </summary>
                  <div className="proj-colors" role="group" aria-label={tr("Couleur du projet")}>
                      {PROJECT_COLORS.map((c) => (
                        <button
                          key={c}
                          type="button"
                          className={`proj-swatch${projectColor(current) === c ? " on" : ""}`}
                          style={{ background: c }}
                          aria-label={tr("Couleur {0}", c)}
                          aria-pressed={projectColor(current) === c}
                          onClick={() => void updateProject(current.id, { color: c }, profile || undefined).then(refresh, (e) => setErr(String(e?.message ?? e)))}
                        />
                      ))}
                      {projectColor(current) && (
                        <button type="button" className="link-btn" onClick={() => void updateProject(current.id, { color: "" }, profile || undefined).then(refresh, (e) => setErr(String(e?.message ?? e)))}>
                          {tr("Sans couleur")}
                        </button>
                      )}
                    </div>
                  </details>
                )}
                {current.shared && (
                  <div className="muted small">{tr("Partagé par «")}{" "}{current.owner_profile}{" "}{tr("» : lecture seule.")}</div>
                )}
                {!current.shared && current.shared_with && current.shared_with.length > 0 && (
                  <div className="muted small">
                    {tr("Partagé avec :")}{" "}{current.shared_with.includes("*") ? tr("tous les agents") : current.shared_with.join(", ")}
                  </div>
                )}
              </div>
              <div className="card-actions">
                {!current.isNoProject && (projectCwd(current) || isManaged(current)) && (
                  <button className="btn primary" onClick={() => startHere(current)}>
                    <Icon name="plus" size={16} />
                    {tr("Nouvelle conversation")}
                  </button>
                )}
                {!current.isNoProject && !current.read_only && (
                  <Menu
                    label={tr("Actions du projet")}
                    items={[
                      { label: tr("Modifier"), icon: "pencil", onSelect: () => setMode("edit") },
                      { label: tr("Partager"), icon: "rooms", onSelect: () => setMode("share") },
                      { kind: "separator" },
                      {
                        label: tr("Supprimer le projet"),
                        icon: "trash",
                        danger: true,
                        onSelect: () =>
                          void confirm({
                            title: tr("Supprimer le projet « {0} » ?", current.name),
                            help: isManaged(current) ? tr("Les conversations et l'espace partagé « {0} » restent.", current.workspace ?? "") : tr("Les conversations et les dossiers restent."),
                            ok: tr("Supprimer le projet"),
                            danger: true,
                          }).then((ok) => {
                            if (ok) void act(() => deleteProject(current.id, profile || undefined));
                          }),
                      },
                    ]}
                  />
                )}
              </div>
            </header>
            {current.workspace && (
              <p className="muted small ws-where">
                <Icon name="folderOpen" size={14} />{" "}
                {isManaged(current)
                  ? tr("Dossier géré par Neo : « {0} »", current.workspace)
                  : tr("Espace partagé « {0} »", current.workspace)}{" "}
                <Info about={tr("Fichiers")}>{isManaged(current)
                  ? tr("Dossier géré par Neo : les fichiers et les conversations du projet vivent dans l'espace partagé « {0} », sans dossier d'hôte.", current.workspace)
                  : tr("Les outils des conversations agissent dans l'espace partagé « {0} » ; le dossier d'hôte ci-dessous sert à les ranger dans le projet.", current.workspace)}</Info>
              </p>
            )}
            {current.folders.length > 0 && (
              <ul className="folders">
                {current.folders.map((f) => (
                  <li key={f.path}>
                    <Icon name="folder" size={14} />
                    <code>{f.path}</code>
                    {gone.includes(f.path) && <span className="badge warn">{tr("introuvable")}</span>}
                  </li>
                ))}
              </ul>
            )}
            {gone.length > 0 && (
              <div className="banner" role="status">
                <span className="grow">{tr("Dossier introuvable sur le serveur : les commandes y échoueront.")}</span>
                {!current.read_only && <button type="button" className="btn" onClick={() => setMode("edit")}>{tr("Modifier")}</button>}
              </div>
            )}
            {outside.length > 0 && !current.workspace && (
              <div className="banner" role="status">
                <span className="grow">
                  {tr("L'agent n'a pas accès à ce dossier.")}{" "}
                  <Info about={tr("L'agent n'a pas accès à ce dossier.")}>{tr("L'agent n'a pas accès à {0} : ce dossier n'est sous aucune racine déclarée (tools.roots). Il sert à ranger les conversations, qui travaillent dans leur propre espace.", outside.join(", "))}</Info>
                </span>
              </div>
            )}
            {projectFiles(current) && <ProjectDocuments key={current.id} project={current.id} files={projectFiles(current)!} readOnly={!!current.read_only} />}
            <h2 className="section-title">{tr("Conversations")}</h2>
            <ul className="rows">
              {!sessions && <li className="muted pad">{tr("Chargement…")}</li>}
              {(sessions ?? []).map((s) => (
                <li key={s.id}>
                  <button className="row-main" onClick={() => open(s)}>
                    <span>{sessionLabel(asSessionRow(s))}</span>
                    <span className="muted small">
                      {ago(s.last_active)} · {s.message_count}{" "}{tr("msg")}{s.cwd && s.cwd !== projectCwd(current) ? ` · ${s.cwd}` : ""}
                    </span>
                  </button>
                  <span className="row-end">
                    <Menu
                      label={tr("Actions pour {0}", sessionLabel(asSessionRow(s)))}
                      items={[
                        ...targets
                          .filter((t) => t.id !== current.id)
                          .map((t) => ({
                            label: tr("Déplacer vers {0}", t.name),
                            icon: "folder" as const,
                            onSelect: () => void act(() => moveSession(s.id, t.path ?? "")),
                          })),
                        ...(targets.some((t) => t.id !== current.id) ? [{ kind: "separator" as const }] : []),
                        {
                          label: tr("Supprimer"),
                          icon: "trash" as const,
                          danger: true,
                          onSelect: async () => {
                            if (!(await askConfirm({ title: tr("Supprimer « {0} » ?", sessionLabel(asSessionRow(s))), help: tr("Effacée définitivement. Archivez-la pour la garder."), ok: tr("Supprimer"), danger: true }))) return;
                            void act(async () => {
                              await deleteSession(s.id);
                              window.dispatchEvent(new CustomEvent(TAB_GONE_EVENT, { detail: s.id }));
                              if (s.id === conv.getState().storedId) conv.startDraft();
                            });
                          },
                        },
                      ]}
                    />
                  </span>
                </li>
              ))}
              {sessions?.length === 0 && (
                <li className="list-empty">
                  <strong>{current.isNoProject ? tr("Aucune conversation hors projet") : tr("Aucune conversation dans ce projet")}</strong>
                  {current.isNoProject ? null : projectCwd(current) || isManaged(current) ? (
                    <span>{tr("Démarrez-en une : elle sera rangée ici.")}</span>
                  ) : (
                    <>
                      <span>{tr("Ce projet n'a pas encore de dossier.")}</span>
                      {!current.read_only && (
                        <button type="button" className="btn" onClick={() => setMode("edit")}>
                          <Icon name="folder" size={14} /> {tr("Ajouter un dossier")}
                        </button>
                      )}
                    </>
                  )}
                </li>
              )}
            </ul>
            {projWs && (
              <>
                <h2 className="section-title">{tr("Espace partagé « {0} »", projWs.name)}</h2>
                <WorkspaceDetail
                  embedded
                  w={projWs}
                  me={profile || "default"}
                  profiles={profileNames}
                  projects={projects}
                  rooms={rooms}
                  roomsOn={roomsOn}
                  onChanged={() => {
                    void loadWorkspaces();
                    void refresh();
                  }}
                />
              </>
            )}
          </>
        )}
        {currentWs && mode === "" && (
          <WorkspaceDetail
            key={currentWs.name}
            w={currentWs}
            me={profile || "default"}
            profiles={profileNames}
            projects={projects}
            rooms={rooms}
            roomsOn={roomsOn}
            onChanged={() => {
              void loadWorkspaces();
              void refresh();
            }}
          />
        )}
        {!current && !currentWs && !mode && !err && (
          <div className="list-empty big">
            <strong>{tr("Regroupez vos conversations par dossier")}</strong>
            <button className="btn primary" onClick={() => setMode("new")}>
              <Icon name="plus" size={16} />
              {tr("Nouveau projet")}
            </button>
          </div>
        )}
      </section>
    </div>
    {dialogs}
    </div>
  );
}
