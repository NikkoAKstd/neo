"use client";

import { tr } from "@/lib/i18n";
import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useRouter } from "next/navigation";
import { artifactInfo } from "@/lib/artifactInfo";
import {
  hasStudio,
  bulkArtifacts,
  createFolder,
  deleteArtifact,
  deleteFolder,
  moveArtifact,
  renameFolder,
  type Placement,
  type ArtifactFolder,
  fileName,
  getArtifact,
  isMedia,
  kindLabel,
  KINDS,
  listArtifacts,
  listVersions,
  mimeOf,
  OPEN_ARTIFACT_EVENT,
  parseToolResult,
  pendingOf,
  renameArtifact,
  sandboxDoc,
  saveArtifact,
  sizeLabel,
  sourceLang,
  type Artifact,
  type ArtifactVersion,
  type VersionInfo,
} from "@/lib/artifacts";
import { ago } from "@/lib/sessions";
import { downloadFile, fetchObjectUrl } from "@/lib/files";
import { wordDocument } from "@/lib/docx";
import { presentation } from "@/lib/pptx";
import { printDocument } from "@/lib/printDocument";
import { csvTable, markdownTables, workbook, type Table } from "@/lib/xlsx";
import { HttpError, apiFetch } from "@/lib/api";
import { copyText } from "@/lib/clipboard";
import { settleStudio } from "@/lib/studioSettle";
import { mayLeave, useUnsaved } from "@/lib/useUnsaved";
import { errorText } from "@/lib/rpc";
import { useConv, useConvState } from "@/lib/useConversation";
import { useNavParams, useUrlSelection } from "@/lib/urlSelection";
import { LiveFrame } from "./ArtifactLive";
import { Icon, type IconName } from "./Icon";
import { Menu } from "./Menu";
import { useDialogs } from "./Dialogs";
import { MoveDialog, useLongPress, usePlaceOptions } from "./ArtifactPlace";
import { CodeBlock, Markdown } from "./Markdown";
import { StudioHost } from "./studio/StudioHost";
import { DiagramPreview } from "./studio/DiagramPreview";
import { getDeployment } from "@/lib/governance";
import { setEditableBy } from "@/lib/studio";
import { MermaidView } from "./studio/MermaidView";
import { Info } from "./Info";

export function kindIcon(kind: string): IconName {
  switch (kind) {
    case "html":
      return "globe";
    case "svg":
    case "image":
      return "image";
    case "video":
      return "video";
    case "code":
      return "code";
    case "diagram":
    case "mermaid":
    case "excalidraw":
      return "layers";
    case "markdown":
      return "file";
    default:
      return "text";
  }
}

/** Avant de fermer ce qui est ouvert : le Studio finit d'enregistrer, puis ce qui reste non enregistré se demande. */
export async function leaveArtifact(go: () => void): Promise<void> {
  await settleStudio();
  // Laisse l'éditeur dire où il en est (enregistré, ou échec à signaler).
  await new Promise((r) => setTimeout(r, 0));
  if (await mayLeave()) go();
}

const when = (ms: number) => ago(Math.floor(ms / 1000));

/** Une vidéo ou une image générée : `path` est le fichier de l'espace de travail, récupéré avec le jeton puis lu en local (`blob:`). */
function MediaView({ kind, path, title, onSize }: { kind: string; path: string; title: string; onSize?: (bytes: number) => void }) {
  const [url, setUrl] = useState("");
  const [err, setErr] = useState("");
  useEffect(() => {
    let live = true;
    let made = "";
    setUrl("");
    setErr("");
    fetchObjectUrl(path, onSize)
      .then((u) => {
        made = u;
        if (live) setUrl(u);
        else URL.revokeObjectURL(u);
      })
      .catch((e) => live && setErr(errorText(e)));
    return () => {
      live = false;
      if (made) URL.revokeObjectURL(made);
    };
  }, [path, onSize]);
  if (err) {
    return (
      <div className="art-error" role="alert">
        <Icon name="alert" size={14} /> {tr("Le fichier n'a pas pu être lu : {0}", err)}
      </div>
    );
  }
  if (!url) return <div className="art-skeleton" aria-busy="true" />;
  return (
    <div className="art-media-wrap">
      {kind === "video" ? (
        <video className="art-media" src={url} controls preload="metadata" aria-label={title} />
      ) : (
        // eslint-disable-next-line @next/next/no-img-element
        <img className="art-media" src={url} alt={title} />
      )}
    </div>
  );
}

/** Le rendu d'un contenu : aperçu selon le type, ou source colorée. HTML et SVG tournent dans un cadre isolé. */
export function ArtifactRender({ artifact, content, source, onSize, current, onOpenStudio }: { artifact: Pick<Artifact, "kind" | "language" | "title"> & { id?: string; version?: number }; content: string; source: boolean; onSize?: (bytes: number) => void; current?: boolean; onOpenStudio?: () => void }) {
  const lang = sourceLang(artifact);
  if (artifact.kind === "mermaid" && !source) return <MermaidView code={content} title={artifact.title} />;
  if ((artifact.kind === "diagram" || artifact.kind === "excalidraw") && !source && artifact.id) return <DiagramPreview id={artifact.id} kind={artifact.kind} content={content} version={artifact.version} title={artifact.title} current={current !== false} onOpenStudio={onOpenStudio} />;
  if (isMedia(artifact.kind)) return <MediaView onSize={onSize} kind={artifact.kind} path={content} title={artifact.title} />;
  if (source || artifact.kind === "code" || artifact.kind === "text") {
    return (
      <div className="art-code">
        <CodeBlock code={content} lang={content.length > 200_000 ? null : lang} />
      </div>
    );
  }
  if (artifact.kind === "markdown") {
    return (
      <div className="art-doc">
        <Markdown text={content} />
      </div>
    );
  }
  // Une ancienne version garde ses propres chiffres : seule la page courante est tenue à jour.
  if (artifact.kind === "html") return <LiveFrame id={current === false ? undefined : artifact.id} title={artifact.title} content={content} />;
  return (
    <iframe
      className={`art-frame ${artifact.kind}`}
      title={tr("Aperçu : {0}", artifact.title)}
      // Même cadre isolé que pour une page HTML (voir LiveFrame).
      sandbox="allow-scripts allow-modals allow-popups-to-escape-sandbox"
      referrerPolicy="no-referrer"
      srcDoc={sandboxDoc(content, "svg")}
    />
  );
}

/** The tables an artifact holds: those of a document, or the whole of a CSV file. */
const tablesOf = (a: Artifact, content: string): Table[] =>
  a.kind === "markdown" ? markdownTables(content) : a.kind === "code" && a.language.toLowerCase() === "csv" ? [csvTable(content)] : [];

function save(name: string, data: BlobPart, type: string) {
  const url = URL.createObjectURL(new Blob([data], { type }));
  const link = document.createElement("a");
  link.href = url;
  link.download = name;
  document.body.appendChild(link);
  link.click();
  link.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

const download = (a: Artifact, content: string) => save(fileName(a), content, `${mimeOf(a.kind)};charset=utf-8`);

const downloadExcel = async (a: Artifact, tables: Table[]) => {
  const template = await apiFetch("/api/office/excel-theme").then((r) => (r.ok ? r.text() : undefined), () => undefined);
  save(fileName(a).replace(/\.[^.]+$/, ".xlsx"), workbook(tables, template) as BlobPart, "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet");
};

const downloadWord = async (a: Artifact, content: string) => {
  // 404: the administrator has given no template.
  const template = await apiFetch("/api/office/word-styles").then((r) => (r.ok ? r.text() : undefined), () => undefined);
  save(fileName(a).replace(/\.[^.]+$/, ".docx"), wordDocument(content, template) as BlobPart, "application/vnd.openxmlformats-officedocument.wordprocessingml.document");
};

const downloadPowerPoint = async (a: Artifact, content: string) => {
  const template = await apiFetch("/api/office/powerpoint-theme").then((r) => (r.ok ? r.text() : undefined), () => undefined);
  save(fileName(a).replace(/\.[^.]+$/, ".pptx"), presentation(content, a.title, template) as BlobPart, "application/vnd.openxmlformats-officedocument.presentationml.presentation");
};

/**
 * Un artefact ouvert : en-tête (titre, type, version), bascule Aperçu / Code, historique des versions, copie,
 * téléchargement, modification (qui crée une version signée « vous »), renommage et suppression.
 */
export function ArtifactDetail({
  id,
  onClose,
  tools,
  onChanged,
  onDeleted,
  compact,
  refreshKey,
}: {
  id: string;
  onClose?: () => void;
  /** Un bouton de plus dans l'en-tête, avant « Fermer » (le volet du chat s'agrandit). */
  tools?: ReactNode;
  onChanged?: (a: Artifact) => void;
  onDeleted?: () => void;
  compact?: boolean;
  /** Change quand l'agent a écrit une nouvelle version : on recharge la dernière. */
  refreshKey?: number;
}) {
  const [art, setArt] = useState<Artifact | null>(null);
  const [handedFrom, setHandedFrom] = useState("");
  const [ver, setVer] = useState<ArtifactVersion | null>(null);
  const [versions, setVersions] = useState<VersionInfo[]>([]);
  const [pinned, setPinned] = useState<number | null>(null);
  const [source, setSource] = useState(false);
  const [editing, setEditing] = useState<string | null>(null);
  const [renaming, setRenaming] = useState<string | null>(null);
  const [err, setErr] = useState("");
  const [copied, setCopied] = useState(false);
  const [busy, setBusy] = useState(false);
  const [moving, setMoving] = useState(false);
  const [info, setInfo] = useState(false);
  const [mediaSize, setMediaSize] = useState<number | null>(null);
  // Un fichier change (nouvelle version) : sa taille n'est plus connue tant qu'il n'est pas relu.
  useEffect(() => setMediaSize(null), [ver?.content]);
  const [studio, setStudio] = useState(false);
  const [full, setFull] = useState(false);
  const [rights, setRights] = useState<{ edit: boolean; share: boolean }>({ edit: true, share: true });
  const [enterprise, setEnterprise] = useState(false);
  const [studioKey, setStudioKey] = useState(0);
  const { confirm, dialogs } = useDialogs();
  const place = usePlaceOptions(moving || info);

  // Le texte de départ d'une modification et la version dont elle part : le serveur refuse d'écraser une version arrivée entre-temps.
  const [from, setFrom] = useState({ content: "", version: 0 });
  const [clash, setClash] = useState(false);
  useUnsaved(editing !== null && editing !== from.content);

  const load = useCallback(
    (version: number | null) => {
      setErr("");
      return Promise.all([getArtifact(id, version ?? undefined), listVersions(id)])
        .then(([r, v]) => {
          setArt(r.artifact);
          setHandedFrom(r.handed_from ?? "");
          setVer(r.version);
          setVersions(v);
          setRights({ edit: r.can_edit !== false, share: r.can_share !== false });
        })
        .catch((e) => setErr(e instanceof HttpError && e.status === 404 ? tr("Cet artefact n'existe plus, ou vous n'y avez pas accès.") : errorText(e)));
    },
    [id],
  );

  useEffect(() => {
    setPinned(null);
    setEditing(null);
    setClash(false);
    setRenaming(null);
    setSource(false);
    setMediaSize(null);
    setStudio(false);
    setFull(false);
    void load(null);
  }, [id, load]);
  useEffect(() => {
    getDeployment().then((d) => setEnterprise(d.mode === "enterprise")).catch(() => setEnterprise(false));
  }, []);
  // En quittant le Studio, on relit la dernière version (le contenu affiché est celui d'avant les modifications).
  const wasStudio = useRef(false);
  useEffect(() => {
    const now = studio && hasStudio(art?.kind ?? "") ;
    if (wasStudio.current && !now) void load(null);
    wasStudio.current = now;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [studio]);
  // Échap quitte le plein écran du Studio.
  useEffect(() => {
    if (!full) return;
    const k = (e: KeyboardEvent) => e.key === "Escape" && setFull(false);
    window.addEventListener("keydown", k);
    return () => window.removeEventListener("keydown", k);
  }, [full]);
  useEffect(() => {
    if (refreshKey) void load(null);
    // Seul un nouvel écrit de l'agent relance la lecture.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [refreshKey]);

  // Le contenu donné au Studio est figé à son ouverture : chaque enregistrement met `ver` à jour sans recharger l'éditeur.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const studioContent = useMemo(() => ver?.content ?? "", [studio, studioKey, art?.id]);

  if (err && !art) {
    return (
      <div className="art-detail">
        {onClose && (
          <header className="art-head">
            <span className="grow" />
            <button type="button" className="icon-btn" aria-label={tr("Fermer l'artefact")} title={tr("Fermer")} onClick={onClose}>
              <Icon name="close" size={16} />
            </button>
          </header>
        )}
        <div className="art-error">
          <Icon name="alert" size={16} /> {err}
        </div>
      </div>
    );
  }
  if (!art || !ver) {
    return (
      <div className="art-detail" aria-busy="true">
        <div className="art-skeleton" />
      </div>
    );
  }

  const latest = ver.version === art.version;
  const media = isMedia(art.kind);
  const canStudio = hasStudio(art.kind) && rights.edit;
  const inStudio = studio && canStudio && latest;
  const Title = compact ? "h2" : "h1";
  const edit = () => {
    setFrom({ content: ver.content, version: art.version });
    setClash(false);
    setEditing(ver.content);
  };
  const save = (over = false) => {
    if (editing === null) return;
    setBusy(true);
    setErr("");
    saveArtifact(art.id, editing, "", over ? undefined : from.version)
      .then((a) => {
        setClash(false);
        setEditing(null);
        setPinned(null);
        onChanged?.(a);
        void load(null);
      })
      .catch((e) => (e instanceof HttpError && e.status === 409 ? setClash(true) : setErr(errorText(e))))
      .finally(() => setBusy(false));
  };
  const rename = () => {
    if (renaming === null || !renaming.trim() || renaming.trim() === art.title) return setRenaming(null);
    renameArtifact(art.id, renaming)
      .then((a) => {
        setArt(a);
        setRenaming(null);
        onChanged?.(a);
      })
      .catch((e) => setErr(errorText(e)));
  };

  // Quitter la modification ou le Studio : d'abord finir d'enregistrer, puis demander s'il reste quelque chose à perdre.
  const leave = (go: () => void) =>
    void leaveArtifact(() => {
      setEditing(null);
      setClash(false);
      go();
    });
  // Les éditeurs graphiques ont besoin de place : la liste s'efface tant que le Studio est ouvert.
  const roomy = inStudio && !["markdown", "text", "code"].includes(art.kind);

  return (
    <div className={`art-detail${compact ? " compact" : ""}${roomy ? " roomy" : ""}${inStudio && full ? " studio-full" : ""}`}>
      <header className="art-head">
        <span className={`art-kind k-${art.kind}`} aria-hidden="true">
          <Icon name={kindIcon(art.kind)} size={16} />
        </span>
        <div className="art-heading">
          {renaming !== null ? (
            <form
              onSubmit={(e) => {
                e.preventDefault();
                rename();
              }}
            >
              <input
                className="input art-rename"
                aria-label={tr("Titre de l'artefact")}
                autoFocus
                value={renaming}
                maxLength={200}
                onChange={(e) => setRenaming(e.target.value)}
                onBlur={rename}
                onKeyDown={(e) => e.key === "Escape" && setRenaming(null)}
              />
            </form>
          ) : (
            // Sur la page Artefacts (détail seul sur téléphone) le titre porte le niveau 1 ; dans le volet du chat, le 2.
            <Title className="art-title" title={art.title}>
              {art.title}
            </Title>
          )}
          <div className="art-meta">
            <span className="tag">{kindLabel(art.kind)}{art.kind === "code" && art.language ? ` · ${art.language}` : ""}</span>
            <span>{tr("v{0}", ver.version)}</span>
            {!media && <span>{sizeLabel(new Blob([ver.content]).size)}</span>}
            {media && mediaSize !== null && <span>{sizeLabel(mediaSize)}</span>}
            <span title={new Date(ver.created_at).toLocaleString()}>{when(ver.created_at)}</span>
            {handedFrom && <span>{tr("Reprise de {0}", handedFrom)}</span>}
          </div>
        </div>
        <Menu
          label={tr("Actions de l'artefact")}
          items={[
            { label: info ? tr("Masquer les infos") : tr("Infos"), icon: "info", onSelect: () => setInfo(!info) },
            ...(tablesOf(art, ver.content).length > 0
              ? [{ label: tr("Télécharger les tableaux au format Excel"), icon: "download" as const, onSelect: () => downloadExcel(art, tablesOf(art, ver.content)) }]
              : []),
            ...(art.kind === "markdown" ? [{ label: tr("Télécharger au format Word"), icon: "download" as const, onSelect: () => void downloadWord(art, ver.content) }] : []),
            ...(art.kind === "markdown" ? [{ label: tr("Télécharger au format PowerPoint"), icon: "download" as const, onSelect: () => downloadPowerPoint(art, ver.content) }] : []),
            ...(art.kind === "markdown" ? [{ label: tr("Imprimer ou enregistrer en PDF"), icon: "download" as const, onSelect: () => printDocument(fileName(art).replace(/\.[^.]+$/, ""), ver.content) }] : []),
            { label: tr("Renommer"), icon: "pencil", onSelect: () => setRenaming(art.title) },
            { label: tr("Déplacer…"), icon: "folder", onSelect: () => setMoving(true) },
            ...(enterprise && rights.share && !media
              ? [{
                  label: art.editable_by === "anyone" ? tr("Réserver la modification au propriétaire") : tr("Autoriser tous à modifier"),
                  icon: "shield" as const,
                  onSelect: () => {
                    setEditableBy(art.id, art.editable_by === "anyone" ? "owner" : "anyone")
                      .then((a) => { setArt(a); onChanged?.(a); })
                      .catch((e) => setErr(errorText(e)));
                  },
                }]
              : []),
            ...(media ? [] : [{ label: tr("Actualiser"), icon: "refresh" as const, onSelect: () => leave(() => void load(pinned)) }]),
            { kind: "separator" },
            {
              label: tr("Supprimer l'artefact"),
              icon: "trash",
              danger: true,
              onSelect: () => {
                void confirm({ title: tr("Supprimer « {0} » et toutes ses versions ?", art.title), ok: tr("Supprimer"), danger: true }).then((yes) => {
                  if (!yes) return;
                  deleteArtifact(art.id)
                    .then(() => onDeleted?.())
                    .catch((e) => setErr(errorText(e)));
                });
              },
            },
          ]}
        />
        {tools}
        {onClose && (
          <button type="button" className="icon-btn" aria-label={tr("Fermer l'artefact")} title={tr("Fermer")} onClick={() => leave(onClose)}>
            <Icon name="close" size={16} />
          </button>
        )}
      </header>

      <div className="art-toolbar">
        {(!media || canStudio) && (
        <div className="seg" role="tablist" aria-label={tr("Affichage")}>
          <button type="button" role="tab" aria-selected={!source && !inStudio && editing === null} onClick={() => leave(() => { setSource(false); setStudio(false); })}>
            {tr("Aperçu")}
          </button>
          {!media && (
          <button type="button" role="tab" aria-selected={source && !inStudio && editing === null} onClick={() => leave(() => { setSource(true); setStudio(false); })}>
            {tr("Code")}
          </button>
          )}
          {canStudio && (
            <button
              type="button"
              role="tab"
              aria-selected={inStudio}
              disabled={!latest}
              title={latest ? undefined : tr("Le Studio modifie la dernière version : revenez-y d'abord.")}
              onClick={() => !inStudio && leave(() => setStudio(true))}
            >
              {tr("Studio")}
            </button>
          )}
        </div>
        )}
        {!inStudio && versions.length > 1 && <select
          className="input art-versions"
          aria-label={tr("Version")}
          value={ver.version}
          onChange={(e) => {
            const v = Number(e.target.value);
            leave(() => {
              setPinned(v === art.version ? null : v);
              void load(v === art.version ? null : v);
            });
          }}
        >
          {versions.map((v) => (
            <option key={v.version} value={v.version}>
              {/* La version affichée tient en « v3 » : son détail est déjà dans l'en-tête. */}
              {`v${v.version}`}
              {v.version !== ver.version && (v.version === art.version ? tr(" (actuelle)") : "") + (v.author === "user" ? tr(" · vous") : "") + (v.note ? ` · ${v.note}` : "")}
            </option>
          ))}
        </select>}
        <span className="art-spacer" />
        {inStudio && (
          <button type="button" className="icon-btn" title={full ? tr("Quitter le plein écran") : tr("Plein écran")} aria-label={full ? tr("Quitter le plein écran") : tr("Plein écran")} aria-pressed={full} onClick={() => setFull(!full)}>
            <Icon name={full ? "collapse" : "expand"} size={16} />
          </button>
        )}
        {!media && <button
          type="button"
          className="icon-btn"
          title={copied ? tr("Copié") : tr("Copier")}
          aria-label={copied ? tr("Copié") : tr("Copier")}
          onClick={() => void copyText(ver.content).then((ok) => { if (!ok) return setErr(tr("Le navigateur a refusé la copie.")); setCopied(true); setTimeout(() => setCopied(false), 1500); })}
        >
          <Icon name={copied ? "check" : "copy"} size={16} />
        </button>}
        <button
          type="button"
          className="icon-btn"
          title={tr("Télécharger")}
          aria-label={tr("Télécharger")}
          onClick={() => (media ? void downloadFile(ver.content, ver.content.slice(ver.content.lastIndexOf("/") + 1)).catch((e) => setErr(errorText(e))) : download(art, ver.content))}
        >
          <Icon name="download" size={16} />
        </button>
        {media || inStudio ? null : editing === null ? (
          <button type="button" className="btn" onClick={edit}>
            <Icon name="pencil" size={14} />
            <span className="act-txt">{latest ? tr("Modifier") : tr("Repartir de celle-ci")}</span>
          </button>
        ) : (
          <>
            <button type="button" className="btn ghost" onClick={() => leave(() => undefined)}>
              {tr("Annuler")}
            </button>
            <button type="button" className="btn primary" disabled={busy || editing === ver.content} onClick={() => save()}>
              {tr("Enregistrer une version")}
            </button>
          </>
        )}
      </div>
      {!latest && editing === null && (
        <div className="art-note">
          <Icon name="clock" size={14} /> {tr("Vous regardez la version {0} sur {1}.", ver.version, art.version)}{" "}
          <button type="button" className="link-btn" onClick={() => { setPinned(null); void load(null); }}>
            {tr("Revenir à la dernière")}
          </button>
        </div>
      )}
      {err && (
        <div className="art-error" role="alert">
          <Icon name="alert" size={14} /> {err}
        </div>
      )}
      {clash && (
        <div className="studio-bar conflict" role="alert">
          <Icon name="alert" size={14} />
          <span>{tr("Une autre version est arrivée. La vôtre n'est pas enregistrée.")}</span>
          <button type="button" className="btn" disabled={busy} onClick={() => save(true)}>
            {tr("Garder ma version")}
          </button>
          <button type="button" className="btn" onClick={() => leave(() => void load(null))}>
            {tr("Recharger la leur")}
          </button>
        </div>
      )}
      {dialogs}
      {moving && (
        <MoveDialog
          count={1}
          current={{ folder_id: art.folder_id, project_id: art.project_id }}
          folders={place.folders}
          projects={place.projects}
          onClose={() => setMoving(false)}
          onFoldersChanged={place.reload}
          onApply={(p) =>
            moveArtifact(art.id, p).then((a) => {
              setArt(a);
              onChanged?.(a);
            })
          }
        />
      )}
      {info && (
        <dl className="art-info" aria-label={tr("Infos")}>
          {artifactInfo(art, ver, versions, mediaSize, place).map(([label, value]) => (
            <div key={label}>
              <dt>{label}</dt>
              <dd>{value}</dd>
            </div>
          ))}
        </dl>
      )}
      <div className="art-body">
        {inStudio ? (
          <StudioHost
            key={`${art.id}:${studioKey}`}
            art={art}
            content={studioContent}
            onSaved={(a, content) => { setArt(a); setVer((v) => (v ? { ...v, version: a.version, content, created_at: a.updated_at } : v)); onChanged?.(a); }}
            onReload={() => void load(null).then(() => setStudioKey((k) => k + 1))}
          />
        ) : editing !== null ? (
          <textarea
            className="input editor art-editor"
            aria-label={tr("Contenu de l'artefact")}
            spellCheck={false}
            autoFocus
            value={editing}
            onChange={(e) => setEditing(e.target.value)}
          />
        ) : (
          <ArtifactRender artifact={art} content={ver.content} source={source} onSize={setMediaSize} current={latest} onOpenStudio={canStudio && latest ? () => setStudio(true) : undefined} />
        )}
      </div>
    </div>
  );
}

/** La carte d'un appel à `artifact` dans le fil : ce qui a été créé ou révisé, et le bouton pour l'ouvrir. */
export function ArtifactCard({ args, result, running }: { args: unknown; result: unknown; running: boolean }) {
  const done = parseToolResult(result);
  const pending = pendingOf(args);
  const failed = !!result && typeof (result as { error?: unknown }).error === "string" && (result as { error: string }).error !== "";
  if (!done) {
    if (pending.action === "read" || pending.action === "list") return null;
    return (
      <div className={`art-card${failed ? " failed" : ""}`}>
        <span className={`art-kind k-${pending.kind || "text"}`} aria-hidden="true">
          <Icon name={failed ? "alert" : kindIcon(pending.kind)} size={16} />
        </span>
        <span className="art-card-text">
          <strong>{pending.title || tr("Artefact")}</strong>
          <span className="muted small">
            {failed ? tr("L'artefact n'a pas pu être écrit : {0}", String((result as { error: string }).error).slice(0, 160)) : running ? tr("Écriture en cours…") : tr("Sans résultat")}
          </span>
        </span>
      </div>
    );
  }
  if (done.action === "read" || done.action === "list") return null;
  const a = done.artifact;
  const verb = done.action === "create" ? tr("Créé") : tr("Révisé");
  return (
    <button type="button" className="art-card" onClick={() => window.dispatchEvent(new CustomEvent(OPEN_ARTIFACT_EVENT, { detail: a.id }))}>
      <span className={`art-kind k-${a.kind}`} aria-hidden="true">
        <Icon name={kindIcon(a.kind)} size={16} />
      </span>
      <span className="art-card-text">
        <strong>{a.title}</strong>
        <span className="muted small">
          {kindLabel(a.kind)} · {verb} · {tr("v{0}", a.version)}
        </span>
      </span>
      <span className="art-card-open">
        {tr("Ouvrir")}
        <Icon name="panelRight" size={14} />
      </span>
    </button>
  );
}

/** Le volet d'artefact du chat (à droite, comme l'espace de travail). */
export function ArtifactPanel({ id, refreshKey, onClose }: { id: string; refreshKey: number; onClose: () => void }) {
  const [wide, setWide] = useState(false);
  return (
    <aside className={`art-panel${wide ? " wide" : ""}`} aria-label={tr("Artefact")}>
      <ArtifactDetail
        id={id}
        compact={!wide}
        refreshKey={refreshKey}
        onClose={onClose}
        onDeleted={onClose}
        tools={
          <button
            type="button"
            className={`icon-btn art-widen${wide ? " on" : ""}`}
            aria-pressed={wide}
            aria-label={wide ? tr("Réduire le volet") : tr("Agrandir le volet")}
            title={wide ? tr("Réduire le volet") : tr("Agrandir le volet")}
            onClick={() => setWide((w) => !w)}
          >
            <Icon name={wide ? "collapse" : "expand"} size={16} />
          </button>
        }
      />
    </aside>
  );
}

/** Ce que le serveur rend au plus en une liste. */
const LIST_MAX = 500;

/** Le mode « Artefacts » : une table filtrable de tout ce que l'agent a produit, et le détail à droite. */
export function ArtifactsPage() {
  const router = useRouter();
  const conv = useConv();
  const st = useConvState();
  const { ask, confirm, dialogs } = useDialogs();
  const [items, setItems] = useState<Artifact[] | null>(null);
  const [kind, setKind] = useState("");
  const [q, setQ] = useState("");
  const [mine, setMine] = useState(false);
  const [folder, setFolder] = useState("");
  const [project, setProject] = useState("");
  const [selected, setSelected] = useState("");
  const [err, setErr] = useState("");
  const [note, setNote] = useState("");
  // Mode sélection : cases à cocher et barre d'actions (entré par le bouton « Sélectionner » ou par un appui long).
  const [picking, setPicking] = useState(false);
  const [picked, setPicked] = useState<Set<string>>(new Set());
  const [moving, setMoving] = useState(false);
  const opts = usePlaceOptions();
  useUrlSelection(selected, setSelected);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => {
    const u = new URLSearchParams(window.location.search);
    setFolder(u.get("folder") ?? "");
    setProject(u.get("project") ?? "");
  }, []);
  useEffect(() => {
    const u = new URL(window.location.href);
    for (const [k, v] of [["folder", folder], ["project", project]] as const) {
      if (v) u.searchParams.set(k, v);
      else u.searchParams.delete(k);
    }
    if (u.href !== window.location.href) window.history.replaceState(window.history.state, "", u);
  }, [folder, project]);

  const load = useCallback(() => {
    listArtifacts({ limit: LIST_MAX, kind, q, folder, project, session: mine && st.storedId ? st.storedId : undefined })
      .then((r) => {
        setItems(r);
        setErr("");
      })
      .catch((e) => {
        setItems([]);
        setErr(errorText(e));
      });
  }, [kind, q, mine, st.storedId, folder, project]);
  useEffect(() => {
    if (st.conn !== "open" && items !== null) return;
    if (timer.current) clearTimeout(timer.current);
    timer.current = setTimeout(load, q ? 200 : 0);
    return () => {
      if (timer.current) clearTimeout(timer.current);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [load]);

  // La sélection ne garde que ce qui est à l'écran : « Supprimer » n'efface jamais une ligne qu'un filtre a cachée.
  useEffect(() => {
    if (items) setPicked((cur) => (cur.size ? new Set(items.filter((a) => cur.has(a.id)).map((a) => a.id)) : cur));
  }, [items]);
  // La palette, depuis cette page : un autre dossier.
  useNavParams((p) => setFolder(p.get("folder") ?? ""));

  const counts = useMemo(() => {
    const c: Record<string, number> = {};
    for (const a of items ?? []) c[a.kind] = (c[a.kind] ?? 0) + 1;
    return c;
  }, [items]);
  // Seuls les types présents se proposent (ceux de la dernière liste non filtrée par type) : douze boutons pour deux
  // documents prenaient quatre lignes.
  const [present, setPresent] = useState<string[]>([]);
  useEffect(() => {
    if (items && !kind) setPresent(KINDS.filter((k) => counts[k]));
  }, [items, kind, counts]);
  const folderName = (id: string | null) => opts.folders.find((f) => f.id === id)?.name;
  const projectName = (id: string | null) => opts.projects.find((p) => p.id === id)?.name;

  const open = items?.find((a) => a.id === selected);
  const total = items?.length ?? 0;
  const curFolder = opts.folders.find((f) => f.id === folder);

  const stopPicking = () => {
    setPicking(false);
    setPicked(new Set());
  };
  const toggle = (id: string) =>
    setPicked((cur) => {
      const n = new Set(cur);
      if (n.has(id)) n.delete(id);
      else n.add(id);
      return n;
    });
  const press = useLongPress((id) => {
    setPicking(true);
    setPicked(new Set([id]));
    setSelected("");
  });
  const done = (msg: string) => {
    setNote(msg);
    stopPicking();
    load();
    opts.reload();
  };
  const bulkDelete = () =>
    void confirm({
      title: picked.size > 1 ? tr("Supprimer {0} artefacts et toutes leurs versions ?", picked.size) : tr("Supprimer cet artefact et toutes ses versions ?"),
      ok: tr("Supprimer"),
      danger: true,
    }).then((yes) => {
      if (!yes) return;
      bulkArtifacts([...picked], "delete")
        .then((r) => done(tr("{0} artefact(s) supprimé(s).", r.done)))
        .catch((e) => setErr(errorText(e)));
    });
  const newFolder = () =>
    void ask({ title: tr("Nouveau dossier"), label: tr("Nom du dossier"), ok: tr("Créer") }).then((name) => {
      if (!name) return;
      createFolder(name)
        .then((f) => {
          opts.reload();
          setFolder(f.id);
        })
        .catch((e) => setErr(errorText(e)));
    });
  const rename = (f: ArtifactFolder) =>
    void ask({ title: tr("Renommer le dossier"), label: tr("Nom du dossier"), value: f.name, ok: tr("Renommer") }).then((name) => {
      if (name && name !== f.name) renameFolder(f.id, name).then(opts.reload).catch((e) => setErr(errorText(e)));
    });
  const removeFolder = (f: ArtifactFolder) =>
    void confirm({ title: tr("Supprimer le dossier « {0} » ?", f.name), help: tr("Ses artefacts ne sont pas supprimés : ils reviennent à la racine."), ok: tr("Supprimer"), danger: true }).then((yes) => {
      if (!yes) return;
      deleteFolder(f.id)
        .then(() => {
          setFolder("");
          opts.reload();
          load();
        })
        .catch((e) => setErr(errorText(e)));
    });

  const chip = (value: string, label: string, n?: number) => (
    <button key={value || "all"} type="button" aria-pressed={folder === value} onClick={() => setFolder(folder === value ? "" : value)}>
      {value && value !== "none" && <Icon name="folder" size={13} />}
      {label}
      {n ? <span className="count">{n}</span> : null}
    </button>
  );
  const filtered = !!(q || kind || folder || project);
  // Sans dossier créé, pas de rangée de dossiers : seulement de quoi en créer un.
  const hasFolders = opts.folders.length > 0 || !!folder;
  const newFolderBtn = (
    <button type="button" className="btn ghost new-folder" onClick={newFolder}>
      <Icon name="plus" size={13} />
      {tr("Nouveau dossier")}
    </button>
  );

  return (
    <div className={`art-page${selected ? " has-detail" : ""}`}>
      {dialogs}
      <section className="art-list-col" aria-label={tr("Liste des artefacts")}>
        <header className="scene-head">
          <div>
            <h1>{tr("Artefacts")} <Info about={tr("Artefacts")}>{tr("Les documents, pages, images et fichiers que l'agent a produits, versionnés. Demandez-en un dans le chat : « fais-moi une page qui… ».")}</Info></h1>
          </div>
        </header>
        <div className="filters">
          <label className="search-field">
            <Icon name="search" size={15} />
            <input type="search" placeholder={tr("Rechercher un titre")} aria-label={tr("Rechercher un titre")} value={q} onChange={(e) => setQ(e.target.value)} />
          </label>
          <select className="input art-project-filter" aria-label={tr("Projet")} value={project} onChange={(e) => setProject(e.target.value)}>
            <option value="">{tr("Tous les projets")}</option>
            <option value="none">{tr("Sans projet")}</option>
            {opts.projects.map((p) => (
              <option key={p.id} value={p.id}>{p.name}</option>
            ))}
          </select>
          <button type="button" className={`btn${picking ? " primary" : ""}`} aria-pressed={picking} onClick={() => (picking ? stopPicking() : void leaveArtifact(() => setPicking(true)))}>
            <Icon name="check" size={14} />
            {tr("Sélectionner")}
          </button>
          {!hasFolders && newFolderBtn}
          {(kind || present.length > 0) && (
            <div className="seg" role="group" aria-label={tr("Type")}>
              <button type="button" aria-pressed={kind === ""} onClick={() => setKind("")}>
                {tr("Tous")}
              </button>
              {KINDS.filter((k) => k === kind || present.includes(k)).map((k) => (
                <button key={k} type="button" aria-pressed={kind === k} onClick={() => setKind(kind === k ? "" : k)}>
                  <Icon name={kindIcon(k)} size={13} />
                  {kindLabel(k)}
                  {!kind && counts[k] ? <span className="count">{counts[k]}</span> : null}
                </button>
              ))}
            </div>
          )}
          {st.storedId && (
            <label className="check">
              <input type="checkbox" checked={mine} onChange={(e) => setMine(e.target.checked)} />
              {tr("Conversation ouverte seulement")}
            </label>
          )}
        </div>
        {hasFolders && <div className="art-folders">
          <div className="seg" role="group" aria-label={tr("Dossiers")}>
            {chip("", tr("Tous les dossiers"))}
            {chip("none", tr("Sans dossier"))}
            {opts.folders.map((f) => chip(f.id, f.name, f.count))}
          </div>
          {newFolderBtn}
          {curFolder && (
            <Menu
              label={tr("Actions du dossier {0}", curFolder.name)}
              items={[
                { label: tr("Renommer le dossier"), icon: "pencil", onSelect: () => rename(curFolder) },
                { label: tr("Supprimer le dossier"), icon: "trash", danger: true, onSelect: () => removeFolder(curFolder) },
              ]}
            />
          )}
        </div>}
        {err && (
          <div className="art-error" role="alert">
            <Icon name="alert" size={14} /> {err}
          </div>
        )}
        {note && (
          <div className="art-note" role="status">
            <Icon name="check" size={14} /> {note}
          </div>
        )}
        <div className="table-card">
          <table className="data-table">
            <thead hidden={items?.length === 0}>
              <tr>
                {picking && (
                  <th scope="col" className="art-pick">
                    <label className="check-cell">
                      <input
                        type="checkbox"
                        aria-label={tr("Tout sélectionner")}
                        checked={total > 0 && picked.size === total}
                        onChange={(e) => setPicked(e.target.checked ? new Set((items ?? []).map((a) => a.id)) : new Set())}
                      />
                    </label>
                  </th>
                )}
                <th scope="col">{tr("Titre")}</th>
                <th scope="col" className="hide-phone">{tr("Type")}</th>
                <th scope="col" className="num hide-narrow">{tr("Version")}</th>
                <th scope="col" className="num hide-narrow">{tr("Taille")}</th>
                <th scope="col">{tr("Modifié")}</th>
                <th scope="col" className="hide-narrow"><span className="sr-only">{tr("Conversation")}</span></th>
              </tr>
            </thead>
            <tbody>
              {items === null &&
                [0, 1, 2].map((i) => (
                  <tr key={i} className="skeleton-row" aria-hidden="true">
                    <td colSpan={7}>
                      <span className="sk" />
                    </td>
                  </tr>
                ))}
              {items?.map((a) => {
                const on = picked.has(a.id);
                const f = folderName(a.folder_id);
                const pr = projectName(a.project_id);
                return (
                  <tr key={a.id} className={on || (!picking && a.id === selected) ? "selected" : undefined} aria-selected={picking ? on : a.id === selected} {...press.bind(a.id)}>
                    {picking && (
                      <td className="art-pick">
                        <label className="check-cell">
                          <input type="checkbox" aria-label={tr("Sélectionner « {0} »", a.title)} checked={on} onChange={() => toggle(a.id)} />
                        </label>
                      </td>
                    )}
                    <td>
                      <button
                        type="button"
                        className="row-link"
                        onClick={() => {
                          if (press.wasLong()) return;
                          if (picking) toggle(a.id);
                          else void leaveArtifact(() => setSelected(a.id === selected ? "" : a.id));
                        }}
                      >
                        <span className={`art-kind sm k-${a.kind}`} aria-hidden="true" title={kindLabel(a.kind)}>
                          <Icon name={kindIcon(a.kind)} size={14} />
                        </span>
                        <span className="ellipsis">{a.title}</span>
                      </button>
                      {(f || pr) && (
                        <span className="art-where">
                          {f && <span className="tag"><Icon name="folder" size={11} /> {f}</span>}
                          {pr && <span className="tag">{pr}</span>}
                        </span>
                      )}
                    </td>
                    <td className="hide-phone">
                      <span className="tag">{kindLabel(a.kind)}</span>
                    </td>
                    <td className="num hide-narrow">{a.version}</td>
                    <td className="num hide-narrow">{isMedia(a.kind) ? "—" : sizeLabel(a.size)}</td>
                    <td className="muted nowrap" title={new Date(a.updated_at).toLocaleString()}>
                      {when(a.updated_at)}
                    </td>
                    <td className="hide-narrow">
                      {a.session_id && (
                        <button
                          type="button"
                          className="btn ghost sm"
                          title={tr("Ouvrir la conversation d'origine")}
                          onClick={() => void conv.resume(a.session_id!, a.title).then(() => router.push("/")).catch((e) => setErr(errorText(e)))}
                        >
                          <Icon name="chat" size={13} />
                          <span className="sr-only">{tr("Ouvrir la conversation d'origine")}</span>
                        </button>
                      )}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
          {items && total === 0 && !err && (
            <div className="table-empty">
              <Icon name="artifact" size={26} />
              <strong>{filtered ? tr("Aucun artefact ne correspond") : tr("Aucun artefact pour l'instant")}</strong>
              <span className="muted">
                {filtered
                  ? tr("Changez la recherche, le type, le dossier ou le projet.")
                  : tr("Ce que l'agent produit apparaît ici.")}
              </span>
            </div>
          )}
        </div>
        {items && total > 0 && !picking && <div className="muted small">{total >= LIST_MAX ? tr("Les {0} plus récents : cherchez ou filtrez pour voir les autres", total) : tr("{0} artefact(s)", total)}{total > 1 ? <span className="touch-only">{" · " + tr("Appui long sur une ligne pour sélectionner.")}</span> : null}</div>}
        {picking && (
          <div className="art-bulk" role="toolbar" aria-label={tr("Actions sur la sélection")}>
            <span className="art-bulk-count" role="status">{tr("{0} sélectionné(s)", picked.size)}</span>
            <button type="button" className="btn" disabled={!picked.size} onClick={() => setMoving(true)}>
              <Icon name="folder" size={14} />
              {tr("Déplacer…")}
            </button>
            <button type="button" className="btn danger" disabled={!picked.size} onClick={bulkDelete}>
              <Icon name="trash" size={14} />
              {tr("Supprimer")}
            </button>
            <button type="button" className="btn ghost" onClick={stopPicking}>{tr("Terminer")}</button>
          </div>
        )}
      </section>
      {moving && (
        <MoveDialog
          count={picked.size}
          folders={opts.folders}
          projects={opts.projects}
          onClose={() => setMoving(false)}
          onFoldersChanged={opts.reload}
          onApply={(place: Placement) =>
            bulkArtifacts([...picked], "move", place).then((r) => done(tr("{0} artefact(s) déplacé(s).", r.done)))
          }
        />
      )}
      {selected && !picking && (
        <section className="art-detail-col" aria-label={open?.title ?? tr("Artefact")}>
          <ArtifactDetail
            key={selected}
            id={selected}
            onClose={() => setSelected("")}
            onChanged={(a) => {
              setItems((cur) => cur?.map((x) => (x.id === a.id ? a : x)) ?? cur);
              opts.reload();
            }}
            onDeleted={() => {
              setSelected("");
              load();
              opts.reload();
            }}
          />
        </section>
      )}
    </div>
  );
}
