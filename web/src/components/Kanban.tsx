"use client";

import { agentName } from "@/lib/agentName";
import { useNavParams, useUrlSelection } from "@/lib/urlSelection";
import { colon, tr } from "@/lib/i18n";
import { DocView } from "./Doc";
import { Icon } from "./Icon";
import { TaskOwner } from "./TaskOwner";
import { kanbanOwnerBase } from "@/lib/taskOwner";
import { BoardTools, TaskTools } from "./KanbanExtras";
import { useDialogs } from "./Dialogs";
import { useCallback, useEffect, useRef, useState } from "react";
import {
  COLUMNS,
  COLUMN_LABEL,
  addComment,
  createBoard,
  createTask,
  deleteTask, reclaimTask,
  dispatchNow,
  listBoards,
  loadBoard,
  patchTask,
  addLink,
  removeLink,
  splitTitles,
  parseQuick,
  boardSlug,
  dayKey,
  noonOf,
  taskDetail,
  type Board,
  type BoardView,
  type Task,
  type TaskDetail,
} from "@/lib/kanban";
import { KanbanCalendar, TaskMeta } from "./KanbanCalendar";
import { listProfiles, type ProfileInfo } from "@/lib/projects";
import { errorText } from "@/lib/rpc";
import { useConvState } from "@/lib/useConversation";
import { reveal } from "./settings/common";
import { Info } from "./Info";

function NewTask({ board, profiles, onDone }: { board: string; profiles: ProfileInfo[]; onDone: () => void }) {
  const [title, setTitle] = useState("");
  const [body, setBody] = useState("");
  const [assignee, setAssignee] = useState("");
  const [triage, setTriage] = useState(false);
  const [err, setErr] = useState("");
  const [busy, setBusy] = useState(false);
  return (
    <form
      className="panel form"
      onSubmit={(e) => {
        e.preventDefault();
        if (busy) return;
        setBusy(true);
        setErr("");
        createTask(board, { title, body: body || undefined, assignee: assignee || undefined, triage })
          .then(onDone)
          .catch((x) => setErr(errorText(x)))
          .finally(() => setBusy(false));
      }}
    >
      <label>
        {tr("Titre")}
        <input className="input" value={title} onChange={(e) => setTitle(e.target.value)} required />
      </label>
      <label>
        {tr("Description")}
        <textarea className="input" rows={3} value={body} onChange={(e) => setBody(e.target.value)} />
      </label>
      <label>
        {tr("Agent assigné")}
        <select className="input narrow" value={assignee} onChange={(e) => setAssignee(e.target.value)}>
          <option value="">{tr("(aucun)")}</option>
          {profiles.map((p) => (
            <option key={p.name} value={p.name}>
              {agentName(p.name, p.display_name)}
            </option>
          ))}
        </select>
      </label>
      <label className="check">
        <input type="checkbox" checked={triage} onChange={(e) => setTriage(e.target.checked)} />{" "}{tr("À trier d'abord (le modèle rédige la spécification)")}
      </label>
      {err && <div className="error small">{err}</div>}
      <div className="card-actions">
        <button className="btn primary" disabled={busy || !title.trim()}>{tr("Créer")}</button>
        <button type="button" className="btn" onClick={onDone}>
          {tr("Annuler")}
        </button>
      </div>
    </form>
  );
}

function Drawer({ id, rev, board, titles, profiles, onClose, onChanged }: { id: string; /** Change quand le tableau relu montre cette tâche autrement. */ rev: string; board: string; titles: Record<string, string>; profiles: ProfileInfo[]; onClose: () => void; onChanged: () => void }) {
  const [d, setD] = useState<TaskDetail | null>(null);
  const [comment, setComment] = useState("");
  const [split, setSplit] = useState("");
  const [next, setNext] = useState("");
  const [err, setErr] = useState("");
  const { confirm, dialogs } = useDialogs();
  // Échap ferme le tiroir, sauf pendant une saisie ou un dialogue.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !e.defaultPrevented && !(e.target as HTMLElement | null)?.closest?.("input,textarea,select,[role=dialog],[role=alertdialog],.menu")) onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  const load = useCallback(() => {
    taskDetail(id).then(setD).catch((e) => setErr(errorText(e)));
  }, [id]);
  useEffect(load, [load, rev]);
  // Une exécution en cours avance sans que la tâche change : on la suit.
  const live = d?.task.status === "running";
  useEffect(() => {
    if (!live) return;
    const t = setInterval(() => !document.hidden && load(), 4000);
    return () => clearInterval(t);
  }, [live, load]);
  const acting = useRef(false);
  // Une action à la fois : deux Entrée d'affilée ajouteraient deux suites, deux commentaires.
  const act = async (fn: () => Promise<unknown>) => {
    if (acting.current) return;
    acting.current = true;
    setErr("");
    try {
      await fn();
    } catch (e) {
      setErr(errorText(e));
    } finally {
      acting.current = false;
      // Même après un échec : une suite d'actions a pu s'arrêter en route.
      load();
      onChanged();
    }
  };
  if (!d) return <aside className="drawer">{err ? <div className="error pad">{err}</div> : <div className="muted pad">{tr("Chargement…")}</div>}</aside>;
  const t = d.task;
  return (
    <aside className="drawer" aria-label={tr("Détail de la tâche")}>
      <header className="page-head">
        <h3 className="drawer-title" aria-level={2}>{t.title}</h3>
        <button className="icon-btn" aria-label={tr("Fermer")} onClick={onClose}>
          <Icon name="close" size={16} />
        </button>
      </header>
      {err && <div className="error small">{err}</div>}
      <TaskOwner task={t} base={kanbanOwnerBase(t.id)} onChanged={() => (load(), onChanged())} />
      <label className="small">
        {tr("Statut")}{" "}
        <select className="input narrow" value={t.status} onChange={(e) => void act(() => patchTask(t.id, { status: e.target.value }))}>
          {[...COLUMNS, "archived"].map((s) => (
            <option key={s} value={s}>
              {COLUMN_LABEL[s]}
            </option>
          ))}
        </select>
      </label>
      <div className="task-edit">
        <label className="small">
          {tr("Agent")}{" "}
          <select className="input narrow" value={t.assignee ?? ""} onChange={(e) => void act(() => patchTask(t.id, { assignee: e.target.value }))}>
            <option value="">{tr("(aucun)")}</option>
            {profiles.map((p) => (
              <option key={p.name} value={p.name}>
                {agentName(p.name, p.display_name)}
              </option>
            ))}
          </select>
        </label>
        <label className="small">
          {tr("Priorité")}{" "}
          <input
            key={t.priority}
            className="input narrow"
            type="number"
            min={0}
            max={9}
            defaultValue={t.priority}
            onBlur={(e) => {
              const v = Math.max(0, Math.min(9, Math.round(Number(e.target.value) || 0)));
              if (v !== t.priority) void act(() => patchTask(t.id, { priority: v }));
            }}
          />
        </label>
        <label className="small">
          {tr("Échéance")}{" "}
          <input
            className="input narrow"
            type="date"
            key={t.due ?? "none"}
            defaultValue={t.due ? dayKey(t.due) : ""}
            max="9999-12-31"
            // Au clavier, une date passe par des valeurs intermédiaires : elle s'enregistre en quittant le champ (ou Entrée).
            onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()}
            onBlur={(e) => {
              const v = e.target.value;
              if (v === (t.due ? dayKey(t.due) : "")) return;
              // Date incomplète ou d'une autre époque : on revient à celle de la tâche.
              if (e.target.validity.badInput || (v && Number(v.slice(0, 4)) < 1970)) {
                e.target.value = t.due ? dayKey(t.due) : "";
                return;
              }
              const [y, m, dd] = v.split("-").map(Number);
              void act(() => patchTask(t.id, { due: v ? noonOf(new Date(y!, m! - 1, dd!)) : null }));
            }}
          />
        </label>
        <label className="small">
          {tr("Étiquettes")}{" "}
          <input
            key={(t.labels ?? []).join(",")}
            className="input narrow"
            defaultValue={(t.labels ?? []).join(", ")}
            placeholder={tr("web, urgent")}
            onBlur={(e) => {
              const labels = e.target.value.split(/[,\s]+/).map((x) => x.replace(/^#/, "")).filter(Boolean);
              if (labels.join(",") !== (t.labels ?? []).join(",")) void act(() => patchTask(t.id, { labels }));
            }}
          />
        </label>
      </div>
      <TaskTools task={t} runs={d.runs} profiles={profiles} act={act} />
      {d.links.parents.length > 0 && <div className="muted small">{tr("Dépend de {0} tâche(s)", d.links.parents.length)}</div>}
      <b>{tr("Enchaînement")}</b>
      {d.links.parents.length > 0 && (
        <ul className="folders">
          {d.links.parents.map((p) => (
            <li key={p} className="small">
              {tr("Attend :")}{" "}{titles[p] ?? p}{" "}
              <button className="link-btn" onClick={() => void act(() => removeLink(p, t.id))}>
                {tr("ne plus attendre")}
              </button>
            </li>
          ))}
        </ul>
      )}
      {d.links.children.length > 0 && (
        <ul className="folders">
          {d.links.children.map((c) => (
            <li key={c} className="small">
              {tr("Ensuite :")}{" "}{titles[c] ?? c}
            </li>
          ))}
        </ul>
      )}
      <form
        className="composer inline"
        onSubmit={(e) => {
          e.preventDefault();
          const title = next.trim();
          if (title)
            void act(async () => {
              const r = await createTask(board, { title, assignee: t.assignee ?? undefined, parents: [t.id] });
              setNext("");
              return r;
            });
        }}
      >
        <input className="input" value={next} placeholder={tr("Ajouter une suite (elle attend celle-ci)…")} onChange={(e) => setNext(e.target.value)} />
        <button className="btn">{tr("Ajouter")}</button>
      </form>
      <form
        onSubmit={(e) => {
          e.preventDefault();
          const lines = splitTitles(split);
          if (lines.length)
            void act(async () => {
              for (const title of lines) {
                const sub = await createTask(board, { title, assignee: t.assignee ?? undefined });
                await addLink(sub.task.id, t.id);
              }
              setSplit("");
            });
        }}
      >
        <textarea className="input" rows={3} value={split} placeholder={tr("Découper en sous-tâches : une par ligne.\nCette tâche attendra qu'elles soient finies.")} onChange={(e) => setSplit(e.target.value)} />
        <button className="btn">{tr("Découper")}</button>
      </form>
      {t.block_reason && <div className="note warn">{tr("Bloquée :")}{" "}{t.block_reason}</div>}
      {t.last_failure_error && <div className="note error">{t.last_failure_error}</div>}
      {t.body && <DocView value={t.body} markdown />}
      {t.result && (
        <>
          <b>{tr("Résultat")}</b>
          <DocView value={t.result} markdown />
        </>
      )}
      {d.runs.length > 0 && (
        <>
          <b>{tr("Exécutions")}</b>
          <ul className="folders">
            {d.runs.map((r) => (
              <li key={r.id} className="small">
                {agentName(r.profile)} — {r.status}
                {r.outcome ? ` (${r.outcome})` : ""} {r.summary ?? r.error ?? ""}
              </li>
            ))}
          </ul>
        </>
      )}
      <b>{tr("Commentaires")}</b>
      {d.comments.map((c) => (
        <div key={c.id} className="small">
          <b>{c.author}</b>{colon()}{c.body}
        </div>
      ))}
      <form
        className="composer inline"
        onSubmit={(e) => {
          e.preventDefault();
          if (comment.trim()) void act(() => addComment(t.id, comment.trim()).then(() => setComment("")));
        }}
      >
        <input className="input" value={comment} placeholder={tr("Ajouter un commentaire…")} onChange={(e) => setComment(e.target.value)} />
        <button className="btn">{tr("Envoyer")}</button>
      </form>
      <div className="card-actions">
        <button
          className="btn danger"
          onClick={() => {
            // Une tâche en cours ne se supprime pas : on reprend d'abord son worker (le tour est interrompu).
            const running = t.status === "running";
            const ask = running ? tr("Cette tâche est en cours : arrêter son worker puis la supprimer ?") : tr("Supprimer cette tâche ?");
            void confirm({ title: ask, help: t.title, ok: tr("Supprimer"), danger: true }).then((ok) => {
              if (!ok) return;
              setErr("");
              (running ? reclaimTask(t.id) : Promise.resolve())
                .then(() => deleteTask(t.id))
                .then(() => (onChanged(), onClose()))
                .catch((e) => setErr(errorText(e)));
            });
          }}
        >
          {tr("Supprimer")}
        </button>
      </div>
      {dialogs}
    </aside>
  );
}

type Mode = "board" | "list" | "week" | "month";
const MODES: Array<{ id: Mode; label: string }> = [
  { id: "board", label: tr("Colonnes") },
  { id: "list", label: tr("Liste") },
  { id: "week", label: tr("Semaine") },
  { id: "month", label: tr("Calendrier") },
];

export function Kanban() {
  const st = useConvState();
  const [boards, setBoards] = useState<Board[]>([]);
  const [board, setBoard] = useState("");
  const [view, setView] = useState<BoardView | null>(null);
  const [profiles, setProfiles] = useState<ProfileInfo[]>([]);
  const [open, setOpen] = useState("");
  useUrlSelection(open, setOpen);
  const lastBoard = useRef("");
  // La recherche mène à une tâche d'un autre tableau : il s'ouvre sans la refermer.
  useNavParams((p) => {
    const b = p.get("board");
    if (!b || b === board) return;
    lastBoard.current = "";
    setBoard(b);
  });
  const [creating, setCreating] = useState(false);
  /** Nom du tableau en cours de saisie ; `null` = champ fermé (plus de boîte `prompt` du navigateur). */
  const [newBoard, setNewBoard] = useState<string | null>(null);
  // L'erreur d'une action reste jusqu'à la suivante ; celle de la relecture périodique s'efface quand elle repasse.
  const [err, setErr] = useState("");
  const [offline, setOffline] = useState("");
  const [note, setNote] = useState("");
  useEffect(() => {
    if (!note) return;
    const t = setTimeout(() => setNote(""), 5000);
    return () => clearTimeout(t);
  }, [note]);
  const shownBoard = useRef("");
  const [mode, setMode] = useState<Mode>("board");
  const [quick, setQuick] = useState("");
  const [picked, setPicked] = useState<string[]>([]);
  const [tools, setTools] = useState(false);
  useEffect(() => {
    try {
      const m = localStorage.getItem("neo.kanban.mode");
      if (MODES.some((x) => x.id === m)) setMode(m as Mode);
    } catch {
      /* mode par défaut */
    }
  }, []);
  const chooseMode = (m: Mode) => {
    setMode(m);
    try {
      localStorage.setItem("neo.kanban.mode", m);
    } catch {
      /* sans mémoire */
    }
  };

  const refresh = useCallback(async (slug: string) => {
    if (!slug) return;
    shownBoard.current = slug;
    try {
      const v = await loadBoard(slug);
      // Un autre tableau a été choisi entre-temps.
      if (shownBoard.current !== slug) return;
      setView(v);
      setOffline("");
    } catch (e) {
      if (shownBoard.current === slug) setOffline(errorText(e));
    }
  }, []);

  useEffect(() => {
    if (st.conn !== "open") return;
    listBoards()
      .then((b) => {
        setBoards(b.boards);
        const asked = new URLSearchParams(window.location.search).get("board");
        setBoard((cur) => cur || b.boards.find((x) => x.slug === asked)?.slug || b.current);
      })
      .catch((e) => setErr(errorText(e)));
    listProfiles().then(setProfiles).catch(() => undefined);
  }, [st.conn]);

  useEffect(() => {
    // Rien de l'ancien tableau ne reste sous le nom du nouveau.
    setView(null);
    // Le premier tableau chargé garde la tâche nommée par l'adresse (`?id=`) ; en changer la ferme.
    if (lastBoard.current) setOpen("");
    lastBoard.current = board;
    setPicked([]);
    void refresh(board);
    // Le serveur n'a pas d'événement léger à écouter ici : on relit le tableau (les workers le font bouger).
    const t = setInterval(() => !document.hidden && void refresh(board), 4000);
    return () => clearInterval(t);
  }, [board, refresh]);

  const titles = Object.fromEntries((view?.columns ?? []).flatMap((c) => c.tasks.map((x) => [x.id, x.title] as const)));
  const all = (view?.columns ?? []).filter((c) => c.name !== "archived").flatMap((c) => c.tasks);
  const rows = [...all].sort((a, b) => b.priority - a.priority || b.created_at - a.created_at);
  const agentNames = profiles.map((p) => p.name);
  const adding = useRef(false);
  const addQuick = () => {
    const q = parseQuick(quick, agentNames);
    if (!q.title || adding.current) return;
    adding.current = true;
    setErr("");
    createTask(board, q)
      .then(() => {
        // Ce qui a été tapé pendant l'envoi reste.
        setQuick((cur) => (cur === quick ? "" : cur));
        return refresh(board);
      })
      .catch((e) => setErr(errorText(e)))
      .finally(() => {
        adding.current = false;
      });
  };
  /** Applique un changement à toutes les tâches cochées, puis relit le tableau. */
  const bulk = async (patch: Record<string, unknown>) => {
    setErr("");
    const ids = picked;
    const done = await Promise.allSettled(ids.map((id) => patchTask(id, patch)));
    // Celles qui ont refusé restent cochées, avec la raison : les autres sont faites.
    const failed = ids.filter((_, i) => done[i]!.status === "rejected");
    setPicked(failed);
    const why = done.find((r) => r.status === "rejected");
    if (why?.status === "rejected") setErr(tr("{0} tâche(s) sur {1} n'ont pas changé : {2}", failed.length, ids.length, errorText(why.reason)));
    await refresh(board);
  };
  const move = (t: Task, to: string) => (setErr(""), patchTask(t.id, { status: to })).then(() => refresh(board)).catch((e) => setErr(errorText(e)));

  const shown = all.find((t) => t.id === open);
  const openRev = shown ? JSON.stringify([shown.status, shown.assignee, shown.priority, shown.due, shown.labels, shown.title, shown.comment_count, shown.progress]) : "";
  // Une tâche supprimée ailleurs ne reste pas cochée.
  useEffect(() => {
    if (view) setPicked((cur) => (cur.every((id) => id in titles) ? cur : cur.filter((id) => id in titles)));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [view]);

  return (
    <div className="page-col kanban">
      <header className="page-head bar">
        <div>
          <h1>{tr("Tableau de tâches")} <Info about={tr("Tableau de tâches")}>{tr("Des tâches confiées à des agents ; le répartiteur les lance quand elles sont prêtes.")}</Info></h1>
        </div>
        <button className="btn primary" onClick={() => setCreating(true)}>
          <Icon name="plus" size={16} />
          {tr("Tâche")}
        </button>
      </header>
      <div className="kb-bar" role="group" aria-label={tr("Affichage et outils du tableau")}>
          <select className="input narrow" aria-label={tr("Tableau")} value={board} onChange={(e) => setBoard(e.target.value)}>
            {boards.map((b) => (
              <option key={b.slug} value={b.slug}>
                {b.icon ?? ""} {b.slug === "default" ? tr("Tableau principal") : b.name}
              </option>
            ))}
          </select>
          <button className="btn add-board" aria-label={tr("Nouveau tableau")} title={tr("Nouveau tableau")} aria-expanded={newBoard !== null} onClick={() => setNewBoard(newBoard === null ? "" : null)}>
            <Icon name="plus" size={16} />
            <span className="add-board-txt">{tr("Tableau")}</span>
          </button>
          <div className="seg" role="group" aria-label={tr("Affichage")}>
            {MODES.map((m) => (
              <button key={m.id} type="button" aria-pressed={mode === m.id} onClick={() => chooseMode(m.id)}>
                {m.label}
              </button>
            ))}
          </div>
          <span className="grow" />
          <button
            className="btn"
            title={tr("Réveille le répartiteur")}
            onClick={() => dispatchNow().then(() => setNote(tr("Répartiteur réveillé."))).catch((e) => setErr(errorText(e)))}
          >
            {tr("Répartir")}
          </button>
          <button className="btn" aria-pressed={tools} aria-expanded={tools} onClick={() => setTools((v) => !v)}>
            {tr("Outils")}
          </button>
      </div>
      {tools && board && (
        <div className="pad" ref={reveal}>
          <BoardTools
            board={board}
            name={boards.find((b) => b.slug === board)?.name ?? board}
            profiles={profiles}
            onOpen={setOpen}
            onChanged={() => {
              void listBoards().then((b) => {
                setBoards(b.boards);
                if (!b.boards.some((x) => x.slug === board)) setBoard(b.current);
              });
              void refresh(board);
            }}
          />
        </div>
      )}
      {(err || offline) && <div className="banner error" role="alert">{err || offline}</div>}
      {note && <div className="banner" role="status">{note}</div>}
      {creating && (
        <div className="pad" ref={reveal}>
          <NewTask
            board={board}
            profiles={profiles}
            onDone={() => {
              setCreating(false);
              void refresh(board);
            }}
          />
        </div>
      )}
      {newBoard !== null && (
        <form
          className="quick-add"
          ref={reveal}
          onSubmit={(e) => {
            e.preventDefault();
            const name = newBoard.trim();
            if (!name) return;
            const slug = boardSlug(name);
            createBoard(slug, name)
              .then(() => listBoards())
              .then((b) => {
                setBoards(b.boards);
                setBoard(slug);
                setNewBoard(null);
              })
              .catch((x) => setErr(errorText(x)));
          }}
        >
          <input className="input" autoFocus value={newBoard} aria-label={tr("Nom du nouveau tableau")} placeholder={tr("Nom du nouveau tableau")} onChange={(e) => setNewBoard(e.target.value)} onKeyDown={(e) => e.key === "Escape" && setNewBoard(null)} />
          <button className="btn primary" disabled={!newBoard.trim()}>{tr("Créer")}</button>
          <button type="button" className="btn" onClick={() => setNewBoard(null)}>{tr("Annuler")}</button>
        </form>
      )}
      <form
        className="quick-add"
        onSubmit={(e) => {
          e.preventDefault();
          addQuick();
        }}
      >
        <input className="input" value={quick} aria-label={tr("Saisie rapide")} placeholder={tr("Saisie rapide : Titre !! @agent #étiquette ^vendredi")} onChange={(e) => setQuick(e.target.value)} />
        <button className="btn">{tr("Ajouter")}</button>
      </form>
      {mode === "list" && (
        <div className="board-wrap">
          <div className="task-list">
            {picked.length > 0 && (
              <div className="bulk-bar" role="group" aria-label={tr("Actions groupées")}>
                <b>{picked.length}{" "}{tr("sélectionnée")}{picked.length > 1 ? "s" : ""}</b>
                <select className="input narrow" aria-label={tr("Changer le statut")} value="" onChange={(e) => e.target.value && void bulk({ status: e.target.value })}>
                  <option value="">{tr("Statut…")}</option>
                  {[...COLUMNS, "archived"].map((c) => (
                    <option key={c} value={c}>
                      {COLUMN_LABEL[c]}
                    </option>
                  ))}
                </select>
                <select className="input narrow" aria-label={tr("Assigner à")} value="" onChange={(e) => e.target.value && void bulk({ assignee: e.target.value })}>
                  <option value="">{tr("Assigner à…")}</option>
                  {profiles.map((p) => (
                    <option key={p.name} value={p.name}>
                      {agentName(p.name, p.display_name)}
                    </option>
                  ))}
                </select>
                <button className="link-btn" onClick={() => setPicked([])}>
                  {tr("Tout désélectionner")}
                </button>
              </div>
            )}
            <table className="list-table">
              <thead>
                <tr>
                  <th>
                    <label className="check-cell">
                      <input type="checkbox" aria-label={tr("Tout sélectionner")} checked={rows.length > 0 && picked.length === rows.length} onChange={(e) => setPicked(e.target.checked ? rows.map((t) => t.id) : [])} />
                    </label>
                  </th>
                  <th>{tr("Tâche")}</th>
                  <th>{tr("Statut")}</th>
                  <th>{tr("Agent")}</th>
                  <th>{tr("Échéance · étiquettes")}</th>
                  <th>{tr("Priorité")}</th>
                </tr>
              </thead>
              <tbody>
                {rows.map((t) => (
                  <tr key={t.id} className={t.id === open ? "current" : ""}>
                    <td>
                      <label className="check-cell">
                        <input type="checkbox" aria-label={tr("Sélectionner {0}", t.title)} checked={picked.includes(t.id)} onChange={(e) => setPicked(e.target.checked ? [...picked, t.id] : picked.filter((x) => x !== t.id))} />
                      </label>
                    </td>
                    <td>
                      <button className="link-btn" onClick={() => setOpen(t.id)}>
                        {t.title}
                      </button>
                    </td>
                    <td>{COLUMN_LABEL[t.status] ?? t.status}</td>
                    <td>{t.assignee ?? <span className="muted">—</span>}</td>
                    <td>
                      <TaskMeta t={t} />
                    </td>
                    <td>{t.priority || <span className="muted">0</span>}</td>
                  </tr>
                ))}
                {rows.length === 0 && view && (
                  <tr>
                    <td colSpan={6} className="muted">
                      {tr("Aucune tâche.")}
                    </td>
                  </tr>
                )}
              </tbody>
            </table>
          </div>
          {open && <Drawer key={open} id={open} rev={openRev} board={board} titles={titles} profiles={profiles} onClose={() => setOpen("")} onChanged={() => void refresh(board)} />}
        </div>
      )}
      {(mode === "week" || mode === "month") && (
        <div className="board-wrap">
          <KanbanCalendar tasks={all} view={mode} onOpen={setOpen} onDue={(id, due) => void patchTask(id, { due }).then(() => refresh(board)).catch((e) => setErr(errorText(e)))} />
          {open && <Drawer key={open} id={open} rev={openRev} board={board} titles={titles} profiles={profiles} onClose={() => setOpen("")} onChanged={() => void refresh(board)} />}
        </div>
      )}
      <div className="board-wrap" hidden={mode !== "board"}>
        <div className="board">
          {(view?.columns ?? COLUMNS.map((name) => ({ name, tasks: [] as Task[] })))
            .filter((c) => c.name !== "archived")
            .map((c) => (
              <section
                key={c.name}
                className="col" tabIndex={0}
                onDragOver={(e) => e.preventDefault()}
                onDrop={(e) => {
                  const id = e.dataTransfer.getData("text/plain");
                  const t = view?.columns.flatMap((x) => x.tasks).find((x) => x.id === id);
                  if (t && t.status !== c.name) void move(t, c.name);
                }}
              >
                <h2>
                  {COLUMN_LABEL[c.name] ?? c.name} <span className="muted small">{c.tasks.length}</span>
                </h2>
                {c.tasks.map((t) => (
                  <article
                    key={t.id}
                    className={`task${t.id === open ? " current" : ""}`}
                    draggable
                    onDragStart={(e) => e.dataTransfer.setData("text/plain", t.id)}
                  >
                    <button className="task-main" onClick={() => setOpen(t.id)}>
                      <span>{t.title}</span>
                      {Boolean(t.assignee || t.progress || t.comment_count) && (
                        <span className="muted small">
                          {[
                            t.assignee,
                            t.progress ? `${t.progress.done}/${t.progress.total}` : "",
                            t.comment_count ? tr("{0} commentaire{1}", t.comment_count, t.comment_count > 1 ? "s" : "") : "",
                          ]
                            .filter(Boolean)
                            .join(" · ")}
                        </span>
                      )}
                      <TaskMeta t={t} />
                    </button>
                  </article>
                ))}
              </section>
            ))}
        </div>
        {open && <Drawer key={open} id={open} rev={openRev} board={board} titles={titles} profiles={profiles} onClose={() => setOpen("")} onChanged={() => void refresh(board)} />}
      </div>
    </div>
  );
}
