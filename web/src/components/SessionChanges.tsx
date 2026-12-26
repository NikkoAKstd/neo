"use client";

import { tr } from "@/lib/i18n";
import { useCallback, useEffect, useState } from "react";
import { errorText } from "@/lib/rpc";
import { fallbackMessage, splitByRepo } from "@/lib/commitflow";
import { gitCommit, gitCommitContext, gitRoot, gitStage, gitUnstage, parentPath } from "@/lib/files";
import { filesLine, groupByFile, type Checkpoint, type FileChange } from "@/lib/rollback";
import { useConv } from "@/lib/useConversation";
import { Icon } from "./Icon";
import { DiffBlock } from "./TurnSummary";

type Diff = { stat: string; diff: string } | "loading" | "error";

/** « 2 insertion(s)(+), 1 deletion(s)(-) » (le serveur) devient « +2 −1 », comme dans le mode Code. */
function Stat({ text }: { text: string }) {
  const m = /^(\d+) \D+ (\d+) /.exec(text);
  if (!m) return <span className="muted small">{text}</span>;
  return <span className="code-stat"><span className="add">+{m[1]}</span> <span className="del">−{m[2]}</span></span>;
}

/**
 * Les fichiers que l'agent a écrits dans cette conversation (les instantanés que le démon garde avant chaque écriture) :
 * pour chacun, le diff avec l'état actuel, « Rétablir » (revient à l'état d'avant l'agent ; le démon garde d'abord
 * l'état actuel, c'est donc annulable) et « Garder » (le retire de la liste, sans rien toucher).
 */
export function SessionChanges({ onClose, disabled }: { onClose: () => void; disabled?: boolean }) {
  const conv = useConv();
  const [state, setState] = useState<"loading" | "off" | "ready">("loading");
  const [files, setFiles] = useState<FileChange[]>([]);
  const [kept, setKept] = useState<string[]>([]);
  const [diffs, setDiffs] = useState<Record<string, Diff>>({});
  const [ask, setAsk] = useState<string | null>(null);
  const [err, setErr] = useState("");
  const [note, setNote] = useState("");
  // Le commit des fichiers listés : `prep` (indexation et rédaction du message), `edit` (message à relire), `busy` (commit en cours).
  const [commit, setCommit] = useState<{ phase: "prep" | "edit" | "busy"; root: string; rel: string[]; message: string } | null>(null);

  const load = useCallback(() => {
    conv
      .call<{ enabled?: boolean; checkpoints?: Checkpoint[] }>("rollback.list")
      .then((r) => {
        setErr("");
        if (r.enabled === false) return setState("off");
        setFiles(groupByFile(r.checkpoints ?? []));
        setState("ready");
      })
      .catch((e) => {
        setErr(errorText(e));
        setState("ready");
      });
  }, [conv]);
  useEffect(load, [load]);

  const shown = files.filter((f) => !kept.includes(f.path));

  const toggle = (f: FileChange) => {
    if (diffs[f.path] && diffs[f.path] !== "error") {
      setDiffs((d) => {
        const n = { ...d };
        delete n[f.path];
        return n;
      });
      return;
    }
    setDiffs((d) => ({ ...d, [f.path]: "loading" }));
    conv
      .call<{ stat: string; diff: string }>("rollback.diff", { hash: f.hash })
      .then((r) => setDiffs((d) => ({ ...d, [f.path]: { stat: r.stat, diff: r.diff } })))
      .catch((e) => {
        setErr(errorText(e));
        setDiffs((d) => ({ ...d, [f.path]: "error" }));
      });
  };

  const restore = (f: FileChange) => {
    setAsk(null);
    conv
      .call<{ success?: boolean; error?: string }>("rollback.restore", { hash: f.hash, file_path: f.path })
      .then((r) => {
        if (r.success) {
          setNote(tr("{0} : rétabli.", f.path));
          setErr("");
          setDiffs((d) => {
            const n = { ...d };
            delete n[f.path];
            return n;
          });
          load();
        } else setErr(r.error || tr("Le fichier n'a pas pu être rétabli."));
      })
      .catch((e) => setErr(errorText(e)));
  };

  /** Indexe les fichiers listés (et eux seuls), puis fait rédiger le message par le modèle de la conversation. */
  const startCommit = async () => {
    setErr("");
    setNote("");
    setCommit({ phase: "prep", root: "", rel: [], message: "" });
    try {
      const root = await gitRoot(parentPath(shown[0]?.path ?? ""));
      if (!root) throw new Error(tr("Ces fichiers ne sont pas dans un dépôt git que le serveur voit."));
      const { rel, skipped } = splitByRepo(root, shown.map((f) => f.path));
      if (rel.length === 0) throw new Error(tr("Aucun de ces fichiers n'est dans le dépôt."));
      for (const f of rel) await gitStage(root, f);
      if (skipped.length) setNote(tr("{0} fichier(s) hors du dépôt ne seront pas commités.", skipped.length));
      const ctx = await gitCommitContext(root);
      let message = fallbackMessage(rel);
      try {
        const r = await conv.call<{ text?: string }>("llm.oneshot", { template: "commit_message", variables: { diff: ctx.diff, recent_commits: ctx.recent } });
        if (r.text?.trim()) message = r.text.trim();
      } catch {
        /* le message de repli suffit : la personne le relit de toute façon */
      }
      setCommit({ phase: "edit", root, rel, message });
    } catch (e) {
      setErr(errorText(e));
      setCommit(null);
    }
  };
  const cancelCommit = async () => {
    const c = commit;
    setCommit(null);
    if (c?.root) for (const f of c.rel) await gitUnstage(c.root, f).catch(() => undefined);
  };
  const doCommit = async () => {
    if (!commit || !commit.message.trim()) return;
    setCommit({ ...commit, phase: "busy" });
    try {
      await gitCommit(commit.root, commit.message.trim());
      setNote(tr("Commit créé ({0} fichier{1}). Pas de push : le serveur le refuse.", commit.rel.length, commit.rel.length > 1 ? "s" : ""));
      setCommit(null);
    } catch (e) {
      setErr(errorText(e));
      setCommit({ ...commit, phase: "edit" });
    }
  };

  return (
    <aside className="ws-panel changes-panel" aria-label={tr("Fichiers modifiés")}>
      <div className="ws-head">
        <div className="ws-title">
          <Icon name="git" size={16} /> <span>{tr("Fichiers modifiés")}</span>
        </div>
        <button type="button" className="icon-btn" aria-label={tr("Actualiser")} title={tr("Actualiser")} onClick={load}>
          <Icon name="refresh" size={16} />
        </button>
        <button type="button" className="icon-btn" aria-label={tr("Fermer")} title={tr("Fermer")} onClick={onClose}>
          <Icon name="close" size={16} />
        </button>
      </div>
      <div className="changes-body">
        {state === "loading" && <div className="muted small pad">{tr("Chargement…")}</div>}
        {state === "off" && (
          <div className="muted small pad">
            {tr("Les instantanés sont désactivés : activez")}{" "}<code>tools.checkpoints.enabled</code>{" "}{tr("dans")}{" "}<code>config.yaml</code>{" "}{tr("pour pouvoir revoir et rétablir les fichiers écrits par l'agent.")}
          </div>
        )}
        {state === "ready" && (
          <>
            <div className="muted small pad">{filesLine(shown.length)}</div>
            <ul className="tsum-files changes-list">
              {shown.map((f) => {
                const d = diffs[f.path];
                const ready = d && d !== "loading" && d !== "error" ? d : null;
                return (
                  <li key={f.path}>
                    <button type="button" className="tsum-file" aria-expanded={!!ready} onClick={() => toggle(f)}>
                      <code>{f.path}</code>
                      <span className="muted small">
                        {f.writes > 1 ? tr("{0} écritures", f.writes) : tr("1 écriture")}
                        </span>
                      {ready && <Stat text={ready.stat} />}
                      {d === "loading" && <span className="spinner" aria-hidden="true" />}
                    </button>
                    {ready && <DiffBlock text={ready.diff || tr("(aucun changement lisible)")} />}
                    <div className="tsum-actions">
                      {ask === f.path ? (
                        <span className="tsum-confirm">
                          {tr("Revenir à l'état d'avant l'agent ?")}
                          <button type="button" className="btn danger" disabled={disabled} onClick={() => restore(f)}>
                            {tr("Rétablir")}
                          </button>
                          <button type="button" className="btn ghost" onClick={() => setAsk(null)}>
                            {tr("Annuler")}
                          </button>
                        </span>
                      ) : (
                        <>
                          <button type="button" className="btn ghost" disabled={disabled} title={disabled ? tr("Attendez la fin du tour") : tr("Revenir à l'état d'avant l'agent")} onClick={() => setAsk(f.path)}>
                            <Icon name="refresh" size={14} />{" "}{tr("Rétablir")}
                          </button>
                          <button type="button" className="btn ghost" title={tr("Retirer de la liste, sans toucher au fichier")} onClick={() => setKept((k) => [...k, f.path])}>
                            <Icon name="check" size={14} />{" "}{tr("Garder")}
                          </button>
                        </>
                      )}
                    </div>
                  </li>
                );
              })}
            </ul>
            {shown.length > 0 && !commit && (
              <div className="tsum-actions pad">
                <button type="button" className="btn" disabled={disabled} title={tr("Indexe ces fichiers et propose un message de commit")} onClick={() => void startCommit()}>
                  <Icon name="git" size={14} />{" "}{tr("Commiter ces fichiers…")}
                </button>
              </div>
            )}
            {commit && (
              <div className="pad commit-box">
                {commit.phase === "prep" ? (
                  <div className="muted small">
                    <span className="spinner" aria-hidden="true" />{" "}{tr("Indexation et rédaction du message…")}
                  </div>
                ) : (
                  <>
                    <label className="muted small" htmlFor="commit-msg">
                      {tr("Message de commit (")}{commit.rel.length}{" "}{tr("fichier")}{commit.rel.length > 1 ? "s" : ""}{" "}{tr("indexé")}{commit.rel.length > 1 ? "s" : ""})
                    </label>
                    <textarea id="commit-msg" className="input" rows={4} value={commit.message} disabled={commit.phase === "busy"} onChange={(e) => setCommit({ ...commit, message: e.target.value })} />
                    <div className="tsum-actions">
                      <button type="button" className="btn primary" disabled={commit.phase === "busy" || !commit.message.trim()} onClick={() => void doCommit()}>
                        {tr("Commiter")}
                      </button>
                      <button type="button" className="btn ghost" disabled={commit.phase === "busy"} onClick={() => void cancelCommit()}>
                        {tr("Annuler")}
                      </button>
                    </div>
                  </>
                )}
              </div>
            )}
          </>
        )}
        {note && <div className="muted small pad">{note}</div>}
        {err && <div className="error small pad">{err}</div>}
      </div>
    </aside>
  );
}
