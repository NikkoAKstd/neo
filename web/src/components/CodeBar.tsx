"use client";

import { tr, trn } from "@/lib/i18n";
import { useCallback, useEffect, useRef, useState } from "react";
import {
  codeDiff, codeFetch, codePrepare, codePull, codePush, codeState, codeText, codeWatch, forgeName, isUnpushed, pullLabel, pullWord, repoPath, shortRepo, stepText, watchText, type CodeInfo,
} from "@/lib/code";
import { errorText } from "@/lib/rpc";
import { ago, patchSession } from "@/lib/sessions";
import { CodeDialog } from "./CodeDialogs";
import { ReviewDialog } from "./CodeReview";
import { Icon } from "./Icon";
import { Menu } from "./Menu";
import { DiffBlock } from "./TurnSummary";

/**
 * Termine une session de code : l'archive et détruit son dossier. Si un travail n'est pas poussé, le serveur refuse et
 * la personne choisit. Rend faux si elle renonce.
 */
export async function endCodeSession(id: string, title: string): Promise<boolean> {
  try {
    await patchSession(id, { archived: true });
    return true;
  } catch (e) {
    const why = errorText(e);
    if (!isUnpushed(why)) throw new Error(codeText(why));
    const choice = await askUnpushed(codeText(why));
    if (choice === "keep") return false;
    if (choice === "push") {
      await codePush(id, title || tr("Travail en cours"));
      await patchSession(id, { archived: true });
    } else await patchSession(id, { archived: true, discard: true });
    return true;
  }
}

type Choice = "push" | "discard" | "keep";
let askUnpushed: (what: string) => Promise<Choice> = () => Promise.resolve("keep");

/** Le dialogue de [`endCodeSession`], posé une fois dans la coquille. */
export function UnpushedHost() {
  const [q, setQ] = useState<{ what: string; done: (c: Choice) => void } | null>(null);
  useEffect(() => {
    askUnpushed = (what) => new Promise((done) => setQ({ what, done }));
    return () => {
      askUnpushed = () => Promise.resolve("keep");
    };
  }, []);
  if (!q) return null;
  const pick = (c: Choice) => {
    setQ(null);
    q.done(c);
  };
  return (
    <CodeDialog title={tr("Ce travail n'est pas encore poussé")} onClose={() => pick("keep")}>
      <p className="muted">{q.what} {tr("Le dossier de travail est détruit quand la session se termine.")}</p>
      <div className="card-actions unpushed">
        <button type="button" className="btn" onClick={() => pick("keep")}>{tr("Garder la session")}</button>
        <button type="button" className="btn danger" onClick={() => pick("discard")}>{tr("Terminer et perdre")}</button>
        <button type="button" data-first className="btn primary" onClick={() => pick("push")}>{tr("Pousser puis terminer")}</button>
      </div>
    </CodeDialog>
  );
}

/** L'état de la session de code, au-dessus de la saisie : où l'on travaille, ce qui a changé, et l'envoi vers la forge. */
export function CodeBar({ id, info, title, running, onEnded }: { id: string; info: CodeInfo; title: string; running: boolean; onEnded: () => void }) {
  const [s, setS] = useState<CodeInfo>(info);
  const [busy, setBusy] = useState("");
  const [note, setNote] = useState<{ text: string; bad?: boolean } | null>(null);
  const [panel, setPanel] = useState(false);
  const [send, setSend] = useState<"push" | "pr" | null>(null);
  const [follow, setFollow] = useState(false);
  const [review, setReview] = useState(false);
  const forId = useRef(id);
  forId.current = id;

  const refresh = useCallback(
    () =>
      codeState(id, true).then(
        (c) => forId.current === id && setS(c),
        () => undefined,
      ),
    [id],
  );
  // La fin d'un tour, et le dossier qui se prépare : l'état est relu.
  useEffect(() => {
    setS(info);
    void refresh();
  }, [info, refresh, running]);
  const making = s.state === "pending" || s.state === "preparing";
  useEffect(() => {
    if (!making) return;
    const t = setInterval(() => !document.hidden && void refresh(), 1000);
    return () => clearInterval(t);
  }, [making, refresh]);

  // Le suivi se fait sur le serveur : ses passages sont relus de temps en temps.
  const watching = s.watch?.state === "watching";
  useEffect(() => {
    if (!watching) return;
    const t = setInterval(() => !document.hidden && void refresh(), 30_000);
    return () => clearInterval(t);
  }, [watching, refresh]);

  const act = async (label: string, f: () => Promise<string | null>) => {
    setBusy(label);
    setNote(null);
    try {
      const text = await f();
      if (text) setNote({ text });
    } catch (e) {
      setNote({ text: errorText(e), bad: true });
    }
    setBusy("");
    void refresh();
  };
  const ch = s.changes;
  const pr = pullLabel(s.pr_url);
  const [on, pull] = [forgeName(s.repo), pullWord(s.repo)];
  const toSend = !s.review && !!ch && (ch.uncommitted > 0 || ch.unpushed > 0);

  return (
    <div className="code-bar">
      <div className="code-line">
        <span className="code-ref" title={`${repoPath(s.repo)} · ${s.work_branch}`}>
          <Icon name="repo" size={15} />
          <span>{shortRepo(s.repo)}</span>
          <Icon name="branch" size={13} />
          <span className="b">{s.work_branch}</span>
        </span>
        {making ? (
          <span className="code-step" role="status"><span className="spinner" aria-hidden="true" /> {stepText(s)}</span>
        ) : s.state === "failed" ? null : (
          ch && ch.files.length > 0 && (
            <button type="button" className="code-stat" aria-expanded={panel} title={tr("Voir les changements")} onClick={() => setPanel(!panel)}>
              <span className="add">+{ch.added}</span> <span className="del">−{ch.removed}</span>
              <span className="sr-only">{tr("Voir les changements")}</span>
              <Icon name={panel ? "chevronDown" : "chevronUp"} size={13} />
            </button>
          )
        )}
        <span className="bar-spacer" />
        {busy && <span className="code-step" role="status"><span className="spinner" aria-hidden="true" /> {busy}</span>}
        {!busy && s.issue && <a className="btn sm ghost" href={s.issue.url} target="_blank" rel="noreferrer">{tr("Issue {0}", `#${s.issue.number}`)}</a>}
        {!busy && s.state === "ready" && pr && <a className="btn sm" href={s.pr_url ?? undefined} target="_blank" rel="noreferrer">{pr}</a>}
        {!busy && pr && s.can_watch && !s.watch && (
          <button type="button" className="btn sm" title={tr("L'agent corrige les contrôles en échec et répond aux relectures")} onClick={() => setFollow(true)}>{tr("Suivre")}</button>
        )}
        {!busy && s.state === "ready" && toSend && (
          <button type="button" className={`btn sm${pr ? " primary" : ""}`} disabled={running && !!ch?.uncommitted} title={running && ch?.uncommitted ? tr("L'agent travaille encore : attendez la fin de son tour.") : undefined} onClick={() => (ch?.uncommitted ? setSend("push") : void act(tr("Envoi…"), () => codePush(id).then(codeText)))}>
            {tr("Pousser")}
          </button>
        )}
        {!busy && s.review && (s.review.ready ? (
          <button type="button" className="btn sm primary" onClick={() => setReview(true)}>{s.review.comments > 0 ? trn(s.review.comments, "Voir {0} commentaire", "Voir {0} commentaires") : tr("Voir la relecture")}</button>
        ) : s.review.sent_at > 0 && !running && <span className="code-step"><Icon name="check" size={13} /> {tr("Relecture envoyée")}</span>)}
        {!busy && s.state === "ready" && !pr && ch && ch.files.length > 0 && (
          <button type="button" className="btn sm primary" disabled={running} title={running ? tr("L'agent travaille encore : attendez la fin de son tour.") : undefined} onClick={() => setSend("pr")}>{tr("Créer la {0}", pull)}</button>
        )}
        <Menu
          label={tr("Actions de la session de code")}
          disabled={!!busy}
          items={[
            { label: tr("Récupérer les nouveautés de {0}", on), icon: "download", disabled: running || s.state !== "ready", onSelect: () => void act(tr("Récupération…"), () => codeFetch(id).then(() => tr("À jour avec {0}.", on))) },
            ...(watching ? [{ label: tr("Ne plus suivre la {0}", pull), icon: "stop" as const, onSelect: () => void act(tr("Arrêt du suivi…"), () => codeWatch(id, false).then(() => null)) }] : []),
            { label: tr("Ouvrir le dépôt sur {0}", on), icon: "globe", onSelect: () => window.open(s.repo_url, "_blank", "noreferrer") },
            { kind: "separator" },
            { label: tr("Terminer la session"), icon: "archive", disabled: running, onSelect: () => void act(tr("Fin de la session…"), async () => ((await endCodeSession(id, title)) ? (onEnded(), null) : null)) },
          ]}
        />
      </div>
      {s.watch && (
        <p className={`code-note code-watch${s.watch.failing > 0 || s.watch.error ? " bad" : ""}`} role="status">
          <Icon name={s.watch.state === "merged" ? "check" : watching ? "refresh" : "info"} size={13} />
          <span>
            {watching && <b>{s.watch.auto ? tr("{0} suivie, envois sans demander :", pull) : tr("{0} suivie :", pull)} </b>}
            {watchText(s.watch, pull)}
            {watching && s.watch.checked_at > 0 && <span className="muted"> {tr("Vu {0}.", ago(s.watch.checked_at))}</span>}
          </span>
          {s.watch.state === "paused" && <button type="button" className="btn sm" disabled={!!busy} onClick={() => void act(tr("Reprise du suivi…"), () => codeWatch(id, true, s.watch!.auto).then(() => null))}>{tr("Reprendre")}</button>}
        </p>
      )}
      {s.state === "failed" && (
        <p className="code-note bad" role="alert">
          {tr("Le dépôt n'a pas pu être cloné : {0}", codeText(s.detail))}{" "}
          <button type="button" className="btn sm" disabled={!!busy} onClick={() => void act(tr("Clone du dépôt…"), () => codePrepare(id).then(() => null))}>{tr("Réessayer")}</button>
        </p>
      )}
      {s.state === "ready" && s.detail && (
        <details className="code-note">
          <summary>{tr("Le script de préparation a échoué ; la session continue sans lui.")}</summary>
          <pre>{s.detail}</pre>
        </details>
      )}
      {note && (
        <p className={`code-note${note.bad ? " bad" : ""}`} role={note.bad ? "alert" : "status"}>
          {note.text}{" "}
          <button type="button" className="icon-btn" aria-label={tr("Fermer")} onClick={() => setNote(null)}><Icon name="close" size={13} /></button>
        </p>
      )}
      {review && (
        <ReviewDialog
          id={id}
          info={s}
          onClose={() => (setReview(false), void refresh())}
          onSent={(n) => {
            setReview(false);
            setNote({ text: n > 0 ? trn(n, "{0} commentaire envoyé.", "{0} commentaires envoyés.") : tr("Message envoyé.") });
            void refresh();
          }}
        />
      )}
      {panel && ch && <Changes id={id} info={s} />}
      {follow && (
        <FollowDialog
          name={pr!}
          repo={s.repo}
          onClose={() => setFollow(false)}
          onFollow={(auto) => {
            setFollow(false);
            void act(tr("Lecture de la {0}…", pull), () => codeWatch(id, true, auto).then(() => null));
          }}
        />
      )}
      {send && (
        <SendDialog
          kind={send}
          info={s}
          title={title}
          onClose={() => setSend(null)}
          onSend={(p) => {
            setSend(null);
            if (send === "push") void act(tr("Envoi…"), () => codePush(id, p.message).then(codeText));
            else void act(tr("Création de la {0}…", pull), () => codePull(id, p).then(() => tr("La {0} est ouverte.", pull)));
          }}
        />
      )}
    </div>
  );
}

/** Ce que le suivi d'une PR fait, et la seule question qu'il pose. */
function FollowDialog({ name, repo, onClose, onFollow }: { name: string; repo: string; onClose: () => void; onFollow: (auto: boolean) => void }) {
  const [auto, setAuto] = useState(false);
  return (
    <CodeDialog title={tr("Suivre la {0}", name)} about={tr("Neo regarde la {0} jusqu'à sa fusion, même si cette page est fermée. Il se remet au travail quand un contrôle échoue, qu'un conflit apparaît ou qu'une personne du dépôt commente.", pullWord(repo))} onClose={onClose}>
      <label className="check">
        <input data-first type="checkbox" checked={auto} onChange={(e) => setAuto(e.target.checked)} /> {tr("Pousser et répondre sans me demander")}
      </label>
      <small>{auto ? tr("Sur cette {0} seulement, avec votre compte {1}.", pullWord(repo), forgeName(repo)) : tr("Une carte attendra votre accord avant chaque envoi.")}</small>
      <div className="card-actions">
        <button type="button" className="btn" onClick={onClose}>{tr("Annuler")}</button>
        <button type="button" className="btn primary" onClick={() => onFollow(auto)}>{tr("Suivre")}</button>
      </div>
    </CodeDialog>
  );
}

/** Les fichiers changés depuis la branche de départ ; un clic montre le diff. */
function Changes({ id, info }: { id: string; info: CodeInfo }) {
  const [diffs, setDiffs] = useState<Record<string, string | null>>({});
  const c = info.changes!;
  // Un nouveau tour a pu changer les fichiers : les diffs ouverts sont relus à la demande.
  useEffect(() => setDiffs({}), [info]);
  const toggle = (path: string) => {
    if (path in diffs) return setDiffs(({ [path]: _, ...rest }) => rest);
    setDiffs((d) => ({ ...d, [path]: null }));
    const show = (text: string) => setDiffs((d) => (path in d ? { ...d, [path]: text } : d));
    codeDiff(id, path).then((t) => show(t || tr("(aucun changement lisible)")), (e) => show(errorText(e)));
  };
  return (
    <div className="code-changes">
      <ul className="tsum-files">
        {c.files.map((f) => (
          <li key={f.path}>
            <button type="button" className="tsum-file" aria-expanded={f.path in diffs} onClick={() => toggle(f.path)}>
              <code>{f.path}</code>
              <span className="code-stat"><span className="add">+{f.added}</span> <span className="del">−{f.removed}</span></span>
            </button>
            {f.path in diffs && (diffs[f.path] === null ? <p className="muted small"><span className="spinner" aria-hidden="true" /> {tr("Chargement…")}</p> : <DiffBlock text={diffs[f.path]!} />)}
          </li>
        ))}
      </ul>
      {c.more_files && <p className="muted small">{tr("Seuls les premiers fichiers sont affichés ; la {0} les montre tous.", pullWord(info.repo))}</p>}
    </div>
  );
}

/** Le message du commit (s'il reste des fichiers sans commit) et, pour une PR, son titre et sa description. */
function SendDialog({ kind, info, title, onClose, onSend }: {
  kind: "push" | "pr";
  info: CodeInfo;
  title: string;
  onClose: () => void;
  onSend: (p: { title: string; body: string; draft: boolean; message?: string }) => void;
}) {
  const left = info.changes?.uncommitted ?? 0;
  const [message, setMessage] = useState(title);
  const [head, setHead] = useState(title);
  const [body, setBody] = useState("");
  const [draft, setDraft] = useState(false);
  const pr = kind === "pr";
  const create = tr("Créer la {0}", pullWord(info.repo));
  const ok = (left === 0 || message.trim() !== "") && (!pr || head.trim() !== "");
  return (
    <CodeDialog wide={pr} title={pr ? create : tr("Pousser sur {0}", info.work_branch)} onClose={onClose}>
      <form
        onSubmit={(e) => {
          e.preventDefault();
          e.stopPropagation();
          if (ok) onSend({ title: head.trim(), body, draft, message: left > 0 ? message.trim() : undefined });
        }}
      >
        {pr && (
          <>
            <label>
              {tr("Titre")}
              <input data-first className="input" value={head} maxLength={200} onChange={(e) => setHead(e.target.value)} />
            </label>
            <label>
              {tr("Description")}
              <textarea className="input" rows={5} value={body} placeholder={tr("Ce qui change, et pourquoi")} onChange={(e) => setBody(e.target.value)} />
            </label>
          </>
        )}
        {left > 0 && (
          <label>
            {tr("Message du commit")}
            <input data-first={pr ? undefined : true} className="input" value={message} maxLength={500} onChange={(e) => setMessage(e.target.value)} />
            <small>{trn(left, "{0} fichier sans commit : un commit est créé avant l'envoi.", "{0} fichiers sans commit : un commit est créé avant l'envoi.")}</small>
          </label>
        )}
        {pr && (
          <label className="check">
            <input type="checkbox" checked={draft} onChange={(e) => setDraft(e.target.checked)} /> {tr("Ouvrir en brouillon")}
          </label>
        )}
        <div className="card-actions">
          <button type="button" className="btn" onClick={onClose}>{tr("Annuler")}</button>
          <button type="submit" className="btn primary" disabled={!ok}>{pr ? create : tr("Pousser")}</button>
        </div>
      </form>
    </CodeDialog>
  );
}
