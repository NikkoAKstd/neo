"use client";

import { colon, tr } from "@/lib/i18n";
import Link from "next/link";
import { useCallback, useEffect, useRef, useState } from "react";
import {
  gitCommit,
  gitDiff,
  gitStage,
  gitStatus,
  gitBranches,
  gitBaseBranches,
  gitReview,
  gitReviewDiff,
  gitRevert,
  gitSwitchBranch,
  gitWorktrees,
  type GitBranch,
  type GitReviewFile,
  type GitWorktree,
  gitUnstage,
  listDir,
  listRoots,
  parentPath,
  readTextInfo,
  writeText,
  writeIfSame,
  fetchObjectUrl,
  isDocumentName,
  isImageName,
  isVideoName,
  type Entry,
  type GitStatus,
  type Root,
} from "@/lib/files";
import { errorText } from "@/lib/rpc";
import { Icon } from "./Icon";
import { DocPanel } from "./Doc";
import { useFileOps } from "./useFileOps";
import { useConvState } from "@/lib/useConversation";
import { useUnsaved } from "@/lib/useUnsaved";
import { useDialogs } from "./Dialogs";
import { Err, reveal } from "./settings/common";
import { Info } from "./Info";

function Git({ path }: { path: string }) {
  const [s, setS] = useState<GitStatus | undefined>(undefined);
  const [diff, setDiff] = useState<{ file: string; text: string } | null>(null);
  const [msg, setMsg] = useState("");
  const [err, setErr] = useState("");
  const [branches, setBranches] = useState<GitBranch[]>([]);
  const [trees, setTrees] = useState<GitWorktree[]>([]);
  const [bases, setBases] = useState<string[]>([]);
  const [scope, setScope] = useState<"uncommitted" | "branch">("uncommitted");
  const [base, setBase] = useState("");
  const [review, setReview] = useState<{ files: GitReviewFile[]; base: string | null } | null>(null);
  const { confirm, dialogs } = useDialogs();
  const load = useCallback(() => {
    gitStatus(path).then(setS).catch((e) => setErr(errorText(e)));
    gitBranches(path).then(setBranches).catch(() => undefined);
    gitWorktrees(path).then(setTrees).catch(() => undefined);
    gitBaseBranches(path).then((b) => setBases(b.map((x) => x.name))).catch(() => undefined);
  }, [path]);
  useEffect(() => {
    if (scope !== "branch") return setReview(null);
    gitReview(path, "branch", base || undefined).then(setReview).catch((e) => setErr(errorText(e)));
  }, [path, scope, base, s]);
  useEffect(load, [load]);
  const acting = useRef(false);
  const act = async (fn: () => Promise<unknown>) => {
    if (acting.current) return;
    acting.current = true;
    try {
      await fn();
      setErr("");
      load();
    } catch (e) {
      setErr(errorText(e));
    } finally {
      acting.current = false;
    }
  };
  if (s === undefined) return <div className="muted small">{tr("Git…")}</div>;
  if (s === null) return <div className="muted small">{tr("Ce dossier n'est pas un dépôt Git.")}</div>;
  return (
    <div className="panel form">
      {dialogs}
      <div className="git-head">
        <Icon name="git" size={15} />
        {branches.some((b) => !b.isRemote) ? (
          <select
            className="input git-switch"
            aria-label={tr("Changer de branche")}
            value={s.branch ?? ""}
            onChange={(e) => {
              const to = e.target.value;
              if (to && to !== s.branch) void act(() => gitSwitchBranch(path, to));
            }}
          >
            {!s.branch && <option value="">{tr("(détachée)")}</option>}
            {branches.filter((b) => !b.isRemote).map((b) => (
              <option key={b.name} value={b.name} disabled={!!b.checkedOut && b.name !== s.branch}>
                {b.name}{b.isDefault ? ` · ${tr("par défaut")}` : ""}{b.checkedOut && b.name !== s.branch ? ` · ${tr("dans un autre dossier")}` : ""}
              </option>
            ))}
          </select>
        ) : (
          <b className="git-branch">{s.branch ?? tr("(détachée)")}</b>
        )}
        <span className="muted small">
          {s.ahead ? `↑${s.ahead} ` : ""}
          {s.behind ? `↓${s.behind} ` : ""}· {tr("{0} fichier(s)", s.changed)} · +{s.added} −{s.removed}
        </span>
      </div>
      {err && <div className="error small">{err}</div>}
      <div className="seg sm git-scope" role="group" aria-label={tr("Périmètre de la revue")}>
        <button type="button" aria-pressed={scope === "uncommitted"} onClick={() => setScope("uncommitted")}>{tr("Non commité")}</button>
        <button type="button" aria-pressed={scope === "branch"} onClick={() => setScope("branch")}>{tr("Depuis la branche de base")}</button>
      </div>
      {scope === "branch" && (
        <>
          <label className="check">
            {tr("Base")}{" "}
            <select className="input" value={base} onChange={(e) => setBase(e.target.value)}>
              <option value="">{review?.base ?? tr("(branche par défaut)")}</option>
              {bases.map((b) => (
                <option key={b} value={b}>{b}</option>
              ))}
            </select>
          </label>
          <ul className="rows">
            {(review?.files ?? []).map((f) => (
              <li key={f.path}>
                <button className="row-main" onClick={() => gitReviewDiff(path, f.path, "branch", base || undefined).then((text) => setDiff({ file: f.path, text })).catch((e) => setErr(errorText(e)))}>
                  <span><code>{f.path}</code></span>
                  <span className="muted small">{f.status} · +{f.added} −{f.removed}</span>
                </button>
              </li>
            ))}
            {review && review.files.length === 0 && <li className="muted pad">{tr("Aucune différence avec la base.")}</li>}
          </ul>
        </>
      )}
      <ul className="rows" hidden={scope === "branch"}>
        {s.files.map((f) => (
          <li key={f.path} className="git-file">
            <button
              className="row-main"
              onClick={() =>
                gitDiff(path, f.path)
                  .then((text) => setDiff({ file: f.path, text }))
                  .catch((e) => setErr(errorText(e)))
              }
            >
              <span>
                <code>{f.path}</code>
              </span>
              <span className="muted small">
                {f.staged ? tr("indexé ") : ""}
                {f.unstaged ? tr("modifié ") : ""}
                {f.untracked ? tr("non suivi ") : ""}
                {f.conflicted ? tr("conflit") : ""}
              </span>
            </button>
            <button className="btn" onClick={() => void act(() => (f.staged && !f.unstaged ? gitUnstage(path, f.path) : gitStage(path, f.path)))}>
              {f.staged && !f.unstaged ? tr("Désindexer") : tr("Indexer")}
            </button>
            {!f.untracked && (
              <button className="btn danger" onClick={() => void confirm({ title: tr("Annuler les modifications de {0} ?", f.path), help: tr("Le fichier revient à sa dernière version commitée ; les modifications sont perdues."), ok: tr("Annuler les modifications"), danger: true }).then((ok) => void (ok && act(() => gitRevert(path, f.path))))}>
                {tr("Annuler")}
              </button>
            )}
          </li>
        ))}
        {s.files.length === 0 && <li className="muted pad">{tr("Arbre propre.")}</li>}
      </ul>
      {diff && (
        <pre className="diff" aria-label={tr("Diff de {0}", diff.file)}>
          {diff.text.split("\n").map((l, i) => (
            <div key={i} className={l.startsWith("+") && !l.startsWith("+++") ? "add" : l.startsWith("-") && !l.startsWith("---") ? "del" : ""}>
              {l || " "}
            </div>
          ))}
        </pre>
      )}
      <form
        className="composer inline"
        onSubmit={(e) => {
          e.preventDefault();
          void act(() => gitCommit(path, msg).then(() => setMsg("")));
        }}
      >
        <input className="input" value={msg} placeholder={tr("Message de commit (ce qui est indexé, sinon tout)")} onChange={(e) => setMsg(e.target.value)} />
        <button className="btn primary" disabled={!msg.trim() || s.files.length === 0}>
          {tr("Commiter")}
        </button>
      </form>
      {trees.length > 1 && (
        <details>
          <summary>{tr("Dossiers de travail liés ({0})", trees.length)}</summary>
          <ul className="rows">
            {trees.map((t) => (
              <li key={t.path}>
                <div className="row-main static">
                  <code>{t.path}</code>
                  <span className="muted small">
                    {t.branch ?? tr("(détachée)")}{t.isMain ? ` · ${tr("principal")}` : ""}{t.locked ? ` · ${tr("verrouillé")}` : ""}
                  </span>
                </div>
              </li>
            ))}
          </ul>
        </details>
      )}
    </div>
  );
}

export function Files() {
  const st = useConvState();
  // `null` : pas encore lus (à ne pas confondre avec « aucun »).
  const [roots, setRoots] = useState<Root[] | null>(null);
  const [dir, setDir] = useState("");
  const [root, setRoot] = useState<Root | null>(null);
  const [entries, setEntries] = useState<Entry[] | null>(null);
  const [file, setFile] = useState<{ path: string; text: string; saved: string; truncated?: boolean; media?: string } | null>(null);
  // L'adresse locale d'une image ou d'une vidéo vit tant qu'elle est ouverte.
  const media = file?.media;
  useEffect(() => () => void (media && URL.revokeObjectURL(media)), [media]);
  const saving = useRef(false);
  const { confirm, dialogs } = useDialogs();
  const dirty = !!file && file.text !== file.saved;
  useUnsaved(dirty);
  /** Ce qui ferme le fichier ouvert demande d'abord, s'il a des changements non enregistrés. */
  const leave = async (go: () => void) => {
    if (dirty && !(await confirm({ title: tr("Abandonner vos modifications ?"), help: tr("« {0} » a des changements non enregistrés.", file.path.split("/").pop() ?? ""), ok: tr("Abandonner"), danger: true }))) return;
    go();
  };
  const [err, setErr] = useState("");
  const [note, setNote] = useState("");

  useEffect(() => {
    if (st.conn !== "open") return;
    listRoots()
      .then((r) => {
        setRoots(r);
        setRoot((cur) => cur ?? r[0] ?? null);
      })
      .catch((e) => setErr(errorText(e)));
  }, [st.conn]);

  useEffect(() => {
    if (root) setDir((d) => d || root.virtual);
  }, [root]);

  const asked = useRef("");
  const load = useCallback(() => {
    if (!dir) return;
    if (asked.current !== dir) setEntries(null);
    asked.current = dir;
    listDir(dir)
      .then((r) => {
        // Un autre dossier a été ouvert entre-temps.
        if (asked.current !== dir) return;
        setEntries(r.entries);
        setErr(r.error ? tr("Dossier illisible ({0}).", r.error) : "");
      })
      .catch((e) => setErr(errorText(e)));
  }, [dir]);
  useEffect(load, [load]);

  const ops = useFileOps({
    dir,
    entries: entries ?? [],
    reload: load,
    say: (text, level) => (level === "error" ? (setNote(""), setErr(text)) : (setErr(""), setNote(text))),
    onMoved: (from, to) =>
      setFile((f) => (f && (f.path === from || f.path.startsWith(`${from}/`)) ? (to === null ? null : { ...f, path: to + f.path.slice(from.length) }) : f)),
    onCreated: (path) => setFile({ path, text: "", saved: "" }),
  });

  /** Enregistre, sauf si le fichier a changé sur le disque depuis son ouverture : là, on demande. */
  const save = async (f = file) => {
    if (!f || f.text === f.saved || !writable || f.truncated || isDocumentName(f.path) || saving.current) return;
    saving.current = true;
    try {
      const same = await writeIfSame(
        () => readTextInfo(f.path).then((r) => r.text),
        f.saved,
        () => writeText(f.path, f.text),
      );
      if (!same) {
        const mine = await confirm({
          title: tr("Ce fichier a changé entre-temps"),
          help: tr("« {0} » a changé depuis l'ouverture. Enregistrer remplace cette version par la vôtre.", f.path.split("/").pop() ?? ""),
          ok: tr("Remplacer par ma version"),
          danger: true,
        });
        if (!mine) return;
        await writeText(f.path, f.text);
      }
      // Ce qui a été tapé pendant l'enregistrement reste « modifié ».
      setFile((cur) => (cur?.path === f.path ? { ...cur, saved: f.text } : cur));
      setErr("");
      setNote(tr("Fichier enregistré."));
    } catch (e) {
      setErr(errorText(e));
    } finally {
      saving.current = false;
    }
  };
  const openFile = (e: Entry) =>
    (isImageName(e.name) || isVideoName(e.name)
      ? fetchObjectUrl(e.path).then((url) => setFile({ path: e.path, text: "", saved: "", media: url }))
      : readTextInfo(e.path).then(({ text, truncated }) => setFile({ path: e.path, text, saved: text, truncated }))
    )
      .then(() => (setErr(""), setNote("")))
      .catch((x) => setErr(`${e.name}${colon()}${errorText(x)}`));

  const atRoot = root ? dir === root.virtual : true;
  const writable = root?.mode === "rw";
  // Le chemin, segment par segment, depuis la racine choisie.
  const crumbs = root
    ? dir
        .slice(root.virtual.length)
        .split("/")
        .filter(Boolean)
        .reduce((acc, name) => [...acc, { name, path: `${acc[acc.length - 1]!.path.replace(/\/$/, "")}/${name}` }], [{ name: root.name, path: root.virtual }])
    : [];

  return (
    <div className="page-layout">
      <aside className={`side-list${!roots?.length ? " side-none" : ""}`} aria-label={tr("Dossiers de l'hôte")}>
        <ul className="sessions">
          {(roots ?? []).map((r) => (
            <li key={r.name} className={root?.name === r.name ? "current" : ""}>
              <button
                className="session-pick"
                onClick={() =>
                  void leave(() => {
                    setRoot(r);
                    setDir(r.virtual);
                    setFile(null);
                  })
                }
              >
                <span className="session-title" style={{ paddingRight: 0 }}>
                  <Icon name="folder" size={15} /> {r.name}
                </span>
                <span className="muted small">{r.mode === "rw" ? tr("lecture et écriture") : tr("lecture seule")}</span>
              </button>
            </li>
          ))}

        </ul>
      </aside>
      <section className="page wide">
        <Err text={err} />
        {note && <div className="banner stuck" role="status">{note}</div>}
        {!roots && !err && <p className="muted">{tr("Chargement…")}</p>}
        {roots?.length === 0 && !err && (
          <div className="empty-page">
            <Icon name="folder" size={28} />
            <h1>{tr("Aucun dossier à parcourir")} <Info about={tr("Aucun dossier à parcourir")}>{tr("Cet écran affiche les dossiers du serveur que Neo a le droit d'ouvrir. Il n'y en a aucun pour l'instant. Les fichiers d'une conversation restent accessibles depuis le chat, avec le panneau en haut à droite.")}</Info></h1>
            <Link href="/" className="btn primary">
              {tr("Ouvrir le chat")}
            </Link>
            <details className="muted small">
              <summary>{tr("Pour l'administrateur")}</summary>
              {tr("Déclarez les dossiers dans")}{" "}<code>tools.roots</code>{" "}{tr("(config.yaml) et activez les outils.")}
            </details>
          </div>
        )}
        {root && (
          <>
            <header className="page-head">
              <div>
                <h1>{root.name}</h1>
                <div className="muted small">
                  <nav className="crumbs" aria-label={tr("Emplacement")}>
                    {crumbs.map((c, i) =>
                      i === crumbs.length - 1 ? (
                        <code key={c.path} aria-current="location">{c.name}</code>
                      ) : (
                        <span key={c.path}>
                          <button type="button" className="link-btn" onClick={() => setDir(c.path)}>{c.name}</button> /{" "}
                        </span>
                      ),
                    )}
                  </nav>
                </div>
              </div>
              <div className="head-actions">
                {writable && (
                  <>
                    <button className="btn" onClick={ops.newFolder}>
                      <Icon name="folder" size={14} /> {tr("Nouveau dossier")}
                    </button>
                    <button className="btn" onClick={ops.newFile}>
                      <Icon name="file" size={14} /> {tr("Nouveau fichier")}
                    </button>
                    <button className="btn" onClick={ops.pickUpload}>
                      <Icon name="upload" size={14} /> {tr("Envoyer des fichiers")}
                    </button>
                  </>
                )}
                {!atRoot && (
                  <button className="btn" onClick={() => setDir(parentPath(dir))}>
                    <Icon name="chevronUp" size={14} /> {tr("Dossier parent")}
                  </button>
                )}
              </div>
            </header>
            <ul className="rows">
              {(entries ?? []).map((e) => (
                <li key={e.path}>
                  <button
                    className="row-main"
                    onClick={() => {
                      if (e.isDirectory) return setDir(e.path);
                      if (file?.path === e.path) return;
                      void leave(() => void openFile(e));
                    }}
                  >
                    <span>
                      <Icon name={e.isDirectory ? "folder" : "file"} size={15} /> {e.name}
                    </span>
                  </button>
                  {!e.isDirectory && (
                    <button className="btn ghost" aria-label={tr("Télécharger {0}", e.name)} title={tr("Télécharger")} onClick={() => ops.download(e)}>
                      <Icon name="download" size={14} />
                    </button>
                  )}
                  {writable && (
                    <>
                      <button className="btn ghost" aria-label={tr("Renommer {0}", e.name)} title={tr("Renommer")} onClick={() => ops.rename(e)}>
                        <Icon name="pencil" size={14} />
                      </button>
                      <button className="btn ghost" aria-label={tr("Supprimer {0}", e.name)} title={tr("Supprimer")} onClick={() => void ops.remove(e)}>
                        <Icon name="trash" size={14} />
                      </button>
                    </>
                  )}
                </li>
              ))}
              {!entries && !err && <li className="muted pad">{tr("Chargement…")}</li>}
              {entries?.length === 0 && !err && <li className="muted pad">{tr("Dossier vide.")}</li>}
            </ul>
            {file && (
              <div
                className="panel form"
                ref={reveal}
                key={file.path}
                onKeyDown={(e) => {
                  if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "s") {
                    e.preventDefault();
                    void save();
                  }
                }}
              >
                {file.truncated && <div className="banner">{tr("Fichier long : seul le début est affiché, en lecture seule.")}</div>}
                {isDocumentName(file.path) && <div className="banner">{tr("Texte extrait du document, en lecture seule.")}</div>}
                {file.media ? (
                  <>
                    <div className="card-title">{file.path.split("/").pop()}</div>
                    {isVideoName(file.path) ? (
                      <video className="file-image" src={file.media} controls preload="metadata" />
                    ) : (
                      // eslint-disable-next-line @next/next/no-img-element
                      <img className="file-image" src={file.media} alt={file.path.split("/").pop() ?? ""} />
                    )}
                  </>
                ) : (
                <DocPanel
                  key={file.path}
                  label={file.path.split("/").pop() ?? tr("Fichier")}
                  title={file.path}
                  path={file.path}
                  value={file.text}
                  dirty={dirty}
                  readOnly={!writable || file.truncated || isDocumentName(file.path)}
                  onChange={(v) => setFile({ ...file, text: v })}
                  rows={18}
                />
                )}
                <div className="card-actions">
                  {writable && !file.truncated && !file.media && !isDocumentName(file.path) ? (
                    <button
                      className="btn primary"
                      disabled={!dirty}
                      title={tr("Enregistrer (Ctrl+S)")}
                      onClick={() => void save()}
                    >
                      {tr("Enregistrer")}
                    </button>
                  ) : (
                    !writable && <span className="muted small">{tr("Racine en lecture seule.")}</span>
                  )}
                  <button className="btn" onClick={() => ops.download({ name: file.path.split("/").pop() ?? "", path: file.path, isDirectory: false })}>
                    {tr("Télécharger")}
                  </button>
                  {writable && (
                    <button className="btn danger" onClick={() => void ops.remove({ name: file.path.split("/").pop() ?? "", path: file.path, isDirectory: false })}>
                      {tr("Supprimer")}
                    </button>
                  )}
                  <button className="btn" onClick={() => void leave(() => setFile(null))}>
                    {tr("Fermer")}
                  </button>
                </div>
              </div>
            )}
            <h2 className="section-title">{tr("Git")}</h2>
            <Git key={dir} path={dir} />
          </>
        )}
      </section>
      {ops.hidden}
      {dialogs}
    </div>
  );
}
