"use client";

import { copyText } from "@/lib/clipboard";
import { tr } from "@/lib/i18n";
import { useCallback, useEffect, useState } from "react";
import { fetchObjectUrl, isImageName, isVideoName, listDir, parentPath, readTextInfo, type Entry } from "@/lib/files";
import { viewKind } from "@/lib/highlight";
import { errorText } from "@/lib/rpc";
import { Icon } from "./Icon";
import { DocView } from "./Doc";
import { useFileOps } from "./useFileOps";

/**
 * Explorateur de l'espace de fichiers de la conversation (`/workspace/<session>`).
 * Étroit : la liste OU le fichier (un retour ramène à la liste), le fichier prend toute la hauteur et les
 * lignes passent à la ligne. Agrandi : la liste à gauche, le fichier à droite, lignes non coupées.
 */
export function WorkspacePanel({ storedId, name, onClose }: { storedId: string; name: string; onClose: () => void }) {
  const home = `/workspace/${storedId}`;
  const [dir, setDir] = useState(home);
  const [entries, setEntries] = useState<Entry[]>([]);
  const [file, setFile] = useState<{ path: string; text: string; truncated: boolean; video?: string; image?: string } | null>(null);
  const [err, setErr] = useState("");
  const [loading, setLoading] = useState(false);
  const [wide, setWide] = useState(false);
  const [wrap, setWrap] = useState(true);
  const [source, setSource] = useState(false);
  const [copied, setCopied] = useState(false);

  useEffect(() => {
    setDir(home);
    setFile(null);
  }, [home]);

  const load = useCallback(() => {
    setLoading(true);
    listDir(dir)
      .then((r) => {
        setEntries([...r.entries].sort((a, b) => Number(b.isDirectory) - Number(a.isDirectory) || a.name.localeCompare(b.name)));
        setErr(r.error && r.error !== "ENOENT" ? tr("Dossier illisible ({0}).", r.error) : "");
      })
      .catch((e) => setErr(errorText(e)))
      .finally(() => setLoading(false));
  }, [dir]);
  useEffect(load, [load]);

  // Échap : d'abord ferme le fichier ouvert (étroit), puis l'agrandissement.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || (e.target as HTMLElement | null)?.closest?.("input,textarea,select,[role=dialog]")) return;
      if (file && !wide) setFile(null);
      else if (wide) setWide(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [file, wide]);

  const open = (e: Entry) => {
    if (e.isDirectory) {
      setFile(null);
      setDir(e.path);
      return;
    }
    setSource(false);
    if (isVideoName(e.name)) {
      fetchObjectUrl(e.path)
        .then((video) => {
          setFile({ path: e.path, text: "", truncated: false, video });
          setErr("");
        })
        .catch((x) => setErr(errorText(x)));
      return;
    }
    if (isImageName(e.name)) {
      fetchObjectUrl(e.path)
        .then((image) => {
          setFile({ path: e.path, text: "", truncated: false, image });
          setErr("");
        })
        .catch((x) => setErr(errorText(x)));
      return;
    }
    readTextInfo(e.path)
      .then(({ text, truncated }) => {
        setFile({ path: e.path, text, truncated });
        setErr("");
      })
      .catch((x) => setErr(errorText(x)));
  };
  const [note, setNote] = useState("");
  const ops = useFileOps({
    dir,
    entries,
    reload: load,
    say: (text, level) => (level === "error" ? (setNote(""), setErr(text)) : (setErr(""), setNote(text))),
    onMoved: (from, to) =>
      setFile((f) => (f && (f.path === from || f.path.startsWith(`${from}/`)) ? (to === null ? null : { ...f, path: to + f.path.slice(from.length) }) : f)),
    onCreated: (path) => setFile({ path, text: "", truncated: false }),
  });
  // The blob URL of a video lives as long as the video is open.
  const videoUrl = file?.video ?? file?.image;
  useEffect(() => () => { if (videoUrl) URL.revokeObjectURL(videoUrl); }, [videoUrl]);
  const copy = () => {
    if (!file) return;
    void copyText(file.text).then((ok) => {
      if (!ok) return;
      setCopied(true);
      setTimeout(() => setCopied(false), 1500);
    });
  };

  const rel = dir === home ? "" : dir.slice(home.length);
  const fileName = file?.path.split("/").pop() ?? "";
  const isMd = file ? viewKind(file.path).kind === "markdown" : false;
  // Étroit, un fichier ouvert remplace la liste ; agrandi, les deux se voient.
  const showList = wide || !file;
  const showFile = !!file;

  return (
    <aside className={`ws-panel${wide ? " wide" : ""}${file ? " has-file" : ""}`} aria-label={tr("Espace de travail")}>
      <div className="ws-head">
        {file && !wide ? (
          <button type="button" className="ws-back" onClick={() => setFile(null)} title={tr("Retour à la liste (Échap)")}>
            <Icon name="chevronRight" size={15} className="flip" />
            <span>{fileName}</span>
          </button>
        ) : (
          <div className="ws-title" title={name}>
            <Icon name="folder" size={16} /> <span>{name}</span>
          </div>
        )}
        <button type="button" className="icon-btn" aria-label={tr("Actualiser")} title={tr("Actualiser")} onClick={load}>
          <Icon name="refresh" size={16} />
        </button>
        <button
          type="button"
          className={`icon-btn${wide ? " on" : ""}`}
          aria-label={wide ? tr("Réduire le volet") : tr("Agrandir le volet")}
          aria-pressed={wide}
          title={wide ? tr("Réduire le volet (Échap)") : tr("Agrandir le volet")}
          onClick={() => setWide((w) => !w)}
        >
          <Icon name={wide ? "collapse" : "expand"} size={16} />
        </button>
        <button type="button" className="icon-btn" aria-label={tr("Fermer l'espace de travail")} onClick={onClose}>
          <Icon name="close" size={16} />
        </button>
      </div>
      <div className="ws-body">
        {showList && (
          <div className="ws-side">
            <div className="ws-path muted small">
              <code>/{rel.replace(/^\//, "")}</code>
              {dir !== home && (
                <button type="button" className="link-btn" onClick={() => setDir(parentPath(dir))}>
                  <Icon name="chevronUp" size={13} />{" "}{tr("Dossier parent")}
                </button>
              )}
            </div>
            <div className="ws-tools">
              <button type="button" className="icon-btn" aria-label={tr("Nouveau dossier")} title={tr("Nouveau dossier")} onClick={ops.newFolder}>
                <Icon name="folder" size={15} />
              </button>
              <button type="button" className="icon-btn" aria-label={tr("Nouveau fichier")} title={tr("Nouveau fichier")} onClick={ops.newFile}>
                <Icon name="plus" size={15} />
              </button>
              <button type="button" className="icon-btn" aria-label={tr("Envoyer des fichiers")} title={tr("Envoyer des fichiers")} onClick={ops.pickUpload}>
                <Icon name="upload" size={15} />
              </button>
            </div>
            {err && <div className="error small pad">{err}</div>}
            {note && !err && <div className="muted small pad">{note}</div>}
            <ul className="ws-list">
              {entries.map((e) => (
                <li key={e.path} className="ws-item">
                  <button type="button" aria-current={file?.path === e.path ? "true" : undefined} onClick={() => open(e)}>
                    <Icon name={e.isDirectory ? "folder" : "file"} size={15} />
                    <span>{e.name}</span>
                  </button>
                  {!e.isDirectory && (
                    <button type="button" className="ws-del" aria-label={tr("Télécharger {0}", e.name)} title={tr("Télécharger")} onClick={() => ops.download(e)}>
                      <Icon name="download" size={14} />
                    </button>
                  )}
                  <button type="button" className="ws-del" aria-label={tr("Renommer {0}", e.name)} title={tr("Renommer")} onClick={() => ops.rename(e)}>
                    <Icon name="pencil" size={14} />
                  </button>
                  <button type="button" className="ws-del" aria-label={tr("Supprimer {0}", e.name)} title={tr("Supprimer")} onClick={() => void ops.remove(e)}>
                    <Icon name="trash" size={14} />
                  </button>
                </li>
              ))}
              {!loading && entries.length === 0 && !err && <li className="list-empty">{tr("Ce dossier est vide.")}</li>}
            </ul>
          </div>
        )}
        {showFile && file && (
          <section className={`ws-file${wrap ? " wrap" : ""}`} aria-label={tr("Fichier {0}", fileName)}>
            <div className="ws-file-head">
              <code title={file.path.slice(home.length)}>{fileName}</code>
              <span className="ws-file-tools">
                {isMd && (
                  <button type="button" className="btn ghost" aria-pressed={source} onClick={() => setSource((s) => !s)}>
                    {source ? tr("Aperçu") : tr("Source")}
                  </button>
                )}
                {!file.video && !file.image && (!isMd || source) && (
                  <button type="button" className="btn ghost" aria-pressed={wrap} title={tr("Couper les longues lignes")} onClick={() => setWrap((w) => !w)}>
                    {tr("Césure")}
                  </button>
                )}
                {!file.video && !file.image && <button type="button" className="btn ghost" onClick={copy}>
                  <Icon name={copied ? "check" : "copy"} size={14} />
                  {copied ? tr("Copié") : tr("Copier")}
                </button>}
                <button
                  type="button"
                  className="icon-btn"
                  aria-label={tr("Supprimer {0}", fileName)}
                  title={tr("Supprimer")}
                  onClick={() => void ops.remove({ name: fileName, path: file.path, isDirectory: false })}
                >
                  <Icon name="trash" size={15} />
                </button>
                <button
                  type="button"
                  className="icon-btn"
                  aria-label={tr("Télécharger {0}", fileName)}
                  title={tr("Télécharger")}
                  onClick={() => ops.download({ name: fileName, path: file.path, isDirectory: false })}
                >
                  <Icon name="download" size={15} />
                </button>
                <button type="button" className="icon-btn" aria-label={tr("Fermer le fichier")} onClick={() => setFile(null)}>
                  <Icon name="close" size={15} />
                </button>
              </span>
            </div>
            {file.truncated && <div className="ws-note">{tr("Aperçu limité au début du fichier (fichier long).")}</div>}
            {file.image ? (
              // eslint-disable-next-line @next/next/no-img-element
              <img className="file-image" src={file.image} alt={fileName} />
            ) : file.video ? (
              <video className="ws-video" src={file.video} controls preload="metadata" aria-label={tr("Vidéo {0}", fileName)} />
            ) : (
              <DocView value={file.text} path={file.path} source={source} empty={tr("Fichier vide.")} />
            )}
          </section>
        )}
      </div>
      {ops.hidden}
    </aside>
  );
}
