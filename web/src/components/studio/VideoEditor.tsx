"use client";

import { tr } from "@/lib/i18n";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import Link from "next/link";
import { Icon } from "../Icon";
import { Menu, type MenuItem } from "../Menu";
import { type Artifact } from "@/lib/artifacts";
import { downloadFile, fetchBlob, fetchObjectUrl, uploadMedia } from "@/lib/files";
import { useUnsaved } from "@/lib/useUnsaved";
import { errorText } from "@/lib/rpc";
import { push, redo, start as begin, undo } from "@/lib/history";
import { clock, editedName, filterPixels, pickRecorderMime, type FilterKind } from "@/lib/imageEdit";
import { FfmpegEngine } from "@/lib/ffmpeg";
import { GIF_MAX_SECONDS, HEIGHTS, NO_JOB, SPEEDS, VIDEO_FILTERS, changes, copies, moveBound, outSeconds, planAudio, planEdit, planGif, previewCss, trimmed, videoExt, type Plan, type VideoFilter, type VideoJob } from "@/lib/videoEdit";
import { useEditorState } from "./EditorMissing";
import { useMediaSave } from "./useMediaSave";
import { MediaBar } from "./MediaBar";
import { Slider, ToolStrip, firstVersionLabel, useFirstVersion, type Tool } from "./MediaTools";

type Capturable = HTMLVideoElement & { captureStream?: () => MediaStream; mozCaptureStream?: () => MediaStream };
type Mode = "cut" | "speed" | "sound" | "filter" | "size" | "export";
/** Les réglages du montage (rien n'est calculé avant l'enregistrement) ; `src` est le fichier dont on part. */
type Edit = Omit<VideoJob, "ext" | "duration"> & { src: string };

const FILTER_LABEL: Record<VideoFilter, () => string> = {
  none: () => tr("Aucun"),
  grayscale: () => tr("Noir et blanc"),
  sepia: () => tr("Sépia"),
  blur: () => tr("Flou"),
  sharpen: () => tr("Netteté"),
  vignette: () => tr("Vignette"),
  negate: () => tr("Négatif"),
};
/** Au-delà, le moteur (mémoire du navigateur) ne suit plus. */
const ENGINE_MAX_BYTES = 400 * 1024 * 1024;
/** `end: 0` : jusqu'au bout, tant que la durée n'est pas connue. */
const fresh = (src: string): Edit => ({ ...NO_JOB, start: 0, end: 0, src });
const same = (a: Edit, b: Edit) => (Object.keys(a) as (keyof Edit)[]).every((k) => a[k] === b[k]);
/** Même vidéo à l'arrivée : « à l'image près » ne compte que s'il y a une découpe. */
const sameResult = (a: Edit, b: Edit) => {
  const n = (e: Edit): Edit => ({ ...e, precise: e.precise && (e.start > 0 || e.end > 0) });
  return same(n(a), n(b));
};

/**
 * L'éditeur de vidéo du Studio. Avec ffmpeg installé (Réglages › Studio) : découpe (sans réencodage, instantanée, ou
 * à l'image près), vitesse, son, filtres, réduction, taille visée, GIF et MP3 ; tout se calcule dans le navigateur.
 * Sans lui : découpe en temps réel par `MediaRecorder` (pas sur Safari). La capture d'image marche partout. Les réglages
 * se voient sur le lecteur et se défont ; seul l'enregistrement calcule un fichier, nouvelle version de l'artefact.
 */
export function VideoEditor({ art, path, onSaved, onReload }: { art: Artifact; path: string; onSaved: (a: Artifact, content: string) => void; onReload: () => void }) {
  const video = useRef<HTMLVideoElement>(null);
  const cancel = useRef(false);
  const stopAt = useRef<number | null>(null);
  const [url, setUrl] = useState("");
  const [err, setErr] = useState("");
  const [duration, setDuration] = useState(0);
  const [height, setHeight] = useState(0);
  const [mode, setMode] = useState<Mode | null>("cut");
  const [hist, setHist] = useState(() => begin(fresh(path)));
  const edit = hist.cur.doc;
  const [saved, setSaved] = useState(edit);
  const sent = useRef(edit);
  const [progress, setProgress] = useState<number | null>(null);
  const [note, setNote] = useState<{ text: string; file?: string } | null>(null);
  const origin = useFirstVersion(art);
  const { status, error, save, keepMine } = useMediaSave(art, (a, content) => {
    setSaved(sent.current);
    onSaved(a, content);
  });
  const engine = useRef<FfmpegEngine | null>(null);
  const { state: ffState } = useEditorState("ffmpeg");
  const { src } = edit;
  const ext = videoExt(src);
  const hasEngine = !!ffState?.installed && !!ext;
  useEffect(() => () => engine.current?.dispose(), []);
  const canCut = typeof MediaRecorder !== "undefined" && typeof document !== "undefined" && "captureStream" in HTMLVideoElement.prototype;

  useEffect(() => {
    let live = true;
    let made = "";
    setDuration(0);
    fetchObjectUrl(src)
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
  }, [src]);

  const meta = () => {
    const v = video.current;
    if (!v) return;
    if (v.duration === Infinity) {
      // Un WebM écrit par un navigateur n'annonce pas sa durée : aller tout au bout la fait connaître.
      v.onseeked = () => {
        v.onseeked = null;
        v.currentTime = 0;
        meta();
      };
      v.currentTime = 1e101;
      return;
    }
    setHeight(v.videoHeight);
    if (Number.isFinite(v.duration) && v.duration > 0) setDuration(v.duration);
  };
  const end = edit.end > 0 ? Math.min(edit.end, duration || edit.end) : duration;
  const job = useMemo<VideoJob | null>(() => (duration > 0 ? { ...edit, end, ext: ext ?? "webm", duration } : null), [edit, end, ext, duration]);
  const edited = src !== path || (!!job && changes(job));
  const dirty = !sameResult(edit, saved);
  useUnsaved(dirty);
  const busy = progress !== null;

  const set = useCallback((o: Partial<Edit>, key = "") => {
    setNote(null);
    setHist((h) => push(h, { ...h.cur.doc, ...o }, key, same));
  }, []);
  const seekTo = (t: number) => {
    const v = video.current;
    stopAt.current = null;
    if (!v) return;
    v.pause();
    v.currentTime = t;
  };
  const bound = (which: "start" | "end", t: number, key = "") => {
    const [s, e] = moveBound([edit.start, end], which, t, duration);
    set({ start: s, end: e >= duration ? 0 : e }, key);
    seekTo(which === "start" ? s : e);
  };

  // Vitesse, son et filtre s'entendent et se voient tout de suite ; l'enregistrement les calcule pour de bon.
  useEffect(() => {
    const v = video.current;
    if (!v) return;
    v.defaultPlaybackRate = edit.speed;
    v.playbackRate = edit.speed;
    v.volume = Math.min(1, edit.volume / 100);
    v.muted = edit.mute;
  }, [url, edit.speed, edit.volume, edit.mute]);
  const playExtract = () => {
    const v = video.current;
    if (!v) return;
    v.currentTime = edit.start;
    stopAt.current = end;
    void v.play().catch((e) => setNote({ text: errorText(e) }));
  };
  const tick = () => {
    const v = video.current;
    if (v && stopAt.current !== null && v.currentTime >= stopAt.current) {
      stopAt.current = null;
      v.pause();
    }
  };

  /** Lance ffmpeg sur la vidéo de départ ; rend les octets produits (ou `null` : annulé ou échoué, `note` le dit). */
  const runEngine = async (plan: Plan): Promise<Uint8Array | null> => {
    setNote(null);
    cancel.current = false;
    video.current?.pause();
    setProgress(0);
    try {
      const input = await (await fetchBlob(src)).arrayBuffer();
      if (input.byteLength > ENGINE_MAX_BYTES) throw new Error(tr("Cette vidéo est trop lourde pour être montée dans le navigateur ({0} Mo au plus).", Math.floor(ENGINE_MAX_BYTES / 1048576)));
      if (cancel.current) return null;
      engine.current ??= new FfmpegEngine();
      return await engine.current.run({ input, inputName: plan.inputName, outputName: plan.outputName, args: plan.args, onProgress: (r) => setProgress(r) });
    } catch (e) {
      const text = errorText(e);
      if (!cancel.current) setNote({ text: /does not contain any stream|matches no streams/i.test(text) ? tr("Cette vidéo n'a pas de son.") : text });
      return null;
    } finally {
      setProgress(null);
    }
  };
  const abort = () => {
    cancel.current = true;
    engine.current?.cancel();
  };
  const store = async (target: string, blob: Blob, text: string) => {
    try {
      await uploadMedia(target, blob);
      setNote({ text, file: target });
    } catch (e) {
      setNote({ text: errorText(e) });
    }
  };
  const exportGif = async () => {
    if (!job) return;
    if (outSeconds(job) > GIF_MAX_SECONDS) return setNote({ text: tr("Un GIF est limité à {0} secondes : raccourcissez l'extrait avec « Découper ».", GIF_MAX_SECONDS) });
    const out = await runEngine(planGif(job));
    if (out) await store(editedName(path, "gif", Date.now(), "gif"), new Blob([out.buffer as ArrayBuffer], { type: "image/gif" }), tr("GIF enregistré à côté de la vidéo."));
  };
  const exportAudio = async () => {
    if (!job) return;
    const out = await runEngine(planAudio(job));
    if (!out) return;
    const a = document.createElement("a");
    a.href = URL.createObjectURL(new Blob([out.buffer as ArrayBuffer], { type: "audio/mpeg" }));
    a.download = editedName(path, "audio", Date.now(), "mp3").split("/").pop()!;
    a.click();
    setTimeout(() => URL.revokeObjectURL(a.href), 10_000);
  };
  const frame = async () => {
    const v = video.current;
    if (!v || !v.videoWidth) return;
    setNote(null);
    const c = document.createElement("canvas");
    c.width = v.videoWidth;
    c.height = v.videoHeight;
    const x = c.getContext("2d")!;
    x.drawImage(v, 0, 0);
    if (edit.filter !== "none") {
      // L'image capturée est celle qu'on voit, filtre compris.
      const px = x.getImageData(0, 0, c.width, c.height);
      const kind: FilterKind = edit.filter === "negate" ? "invert" : edit.filter;
      filterPixels(px.data, c.width, c.height, kind, kind === "blur" ? 40 : 100);
      x.putImageData(px, 0, 0);
    }
    const blob = await new Promise<Blob | null>((r) => c.toBlob(r, "image/png"));
    if (blob) await store(editedName(path, "frame", Date.now(), "png"), blob, tr("Image enregistrée à côté de la vidéo."));
  };

  /** Sans ffmpeg : l'extrait est rejoué et enregistré par le navigateur. */
  const record = async (): Promise<Blob | null> => {
    const v = video.current as Capturable | null;
    if (!v || !canCut) return null;
    const mime = pickRecorderMime((m) => MediaRecorder.isTypeSupported(m));
    const stream = v.captureStream?.() ?? v.mozCaptureStream?.();
    if (!mime || !stream) {
      setNote({ text: tr("Ce navigateur ne sait pas enregistrer l'extrait.") });
      return null;
    }
    setNote(null);
    cancel.current = false;
    stopAt.current = null;
    const from = edit.start;
    const chunks: Blob[] = [];
    const rec = new MediaRecorder(stream, { mimeType: mime, videoBitsPerSecond: 2_000_000, audioBitsPerSecond: 96_000 });
    rec.ondataavailable = (e) => e.data.size && chunks.push(e.data);
    const wasMuted = v.muted;
    v.muted = true;
    v.pause();
    setProgress(0);
    await new Promise<void>((resolve) => {
      v.onseeked = () => resolve();
      v.currentTime = from;
    });
    v.onseeked = null;
    const done = new Promise<void>((resolve) => {
      rec.onstop = () => resolve();
    });
    rec.start(500);
    v.ontimeupdate = () => {
      setProgress(Math.min(1, (v.currentTime - from) / Math.max(0.1, end - from)));
      if (v.currentTime >= end || cancel.current) {
        v.pause();
        if (rec.state !== "inactive") rec.stop();
      }
    };
    v.onended = () => rec.state !== "inactive" && rec.stop();
    let ok = true;
    try {
      await v.play();
      await done;
    } catch (e) {
      ok = false;
      setNote({ text: errorText(e) });
    } finally {
      v.ontimeupdate = null;
      v.onended = null;
      v.muted = wasMuted;
      stream.getTracks().forEach((t) => t.stop());
      setProgress(null);
    }
    return ok && !cancel.current && chunks.length ? new Blob(chunks, { type: "video/webm" }) : null;
  };

  const doSave = async () => {
    if (!job) return;
    sent.current = edit;
    const name = (e: string) => editedName(path, "cut", Date.now(), e);
    if (!changes(job)) {
      // Revenu au point de départ : le fichier d'origine, tel quel, redevient la dernière version.
      try {
        await save(await fetchBlob(src), name(src.split(".").pop() || "mp4"), tr("Retour à l'original"));
      } catch (e) {
        setNote({ text: errorText(e) });
      }
    } else if (hasEngine) {
      const out = await runEngine(planEdit(job));
      if (out) await save(new Blob([out.buffer as ArrayBuffer], { type: job.ext === "mp4" ? "video/mp4" : "video/webm" }), name(job.ext), tr("Montage vidéo"));
    } else {
      const out = await record();
      if (out) await save(out, name("webm"), tr("Extrait de {0} à {1}", clock(edit.start), clock(end)));
    }
  };
  const fromFirst = async () => {
    if (!origin) return;
    try {
      const first = await origin.path();
      setNote(null);
      setHist((h) => push(h, fresh(first), "", same));
    } catch (e) {
      setNote({ text: errorText(e) });
    }
  };

  // Ctrl+Z, Ctrl+Maj+Z, Ctrl+Y, sauf dans un champ qui a son propre historique.
  const keys = useRef<(e: KeyboardEvent) => void>(() => undefined);
  keys.current = (e) => {
    const k = e.key.toLowerCase();
    if (!(e.ctrlKey || e.metaKey) || e.altKey || busy || (k !== "z" && k !== "y")) return;
    if ((e.target as HTMLElement | null)?.closest('textarea, input[type="number"], input[type="text"]')) return;
    e.preventDefault();
    setHist(k === "y" || e.shiftKey ? redo : undo);
  };
  useEffect(() => {
    const f = (e: KeyboardEvent) => keys.current(e);
    window.addEventListener("keydown", f);
    return () => window.removeEventListener("keydown", f);
  }, []);

  if (err) return <div className="art-error" role="alert"><Icon name="alert" size={14} /> {err}</div>;
  if (!url) return <div className="art-skeleton" aria-busy="true" />;
  const tools: Tool<Mode>[] = [
    ...(hasEngine || canCut ? [{ id: "cut" as const, label: tr("Découper"), icon: "scissors" as const }] : []),
    ...(hasEngine
      ? [
          { id: "speed" as const, label: tr("Vitesse"), icon: "gauge" as const },
          { id: "sound" as const, label: tr("Son"), icon: "volume" as const },
          { id: "filter" as const, label: tr("Filtres"), icon: "contrast" as const },
          { id: "size" as const, label: tr("Taille"), icon: "resize" as const },
        ]
      : []),
    { id: "export", label: tr("Exporter"), icon: "download" },
  ];
  const back: MenuItem[] = [
    { label: tr("Annuler tous les réglages"), icon: "undo", disabled: !edited, onSelect: () => set(fresh(path)) },
    ...(origin ? [{ label: firstVersionLabel(origin.version), icon: "film" as const, onSelect: () => void fromFirst() }] : []),
  ];
  const isTrimmed = !!job && trimmed(job);
  return (
    <div className="studio-editor media-editor">
      <MediaBar status={status} error={error} dirty={dirty} onReload={onReload} onKeep={() => void keepMine()}>
        <button type="button" className="icon-btn" disabled={!hist.past.length || busy} title={tr("Défaire")} aria-label={tr("Défaire")} onClick={() => setHist(undo)}><Icon name="undo" size={17} /></button>
        <button type="button" className="icon-btn" disabled={!hist.next.length || busy} title={tr("Refaire")} aria-label={tr("Refaire")} onClick={() => setHist(redo)}><Icon name="redo" size={17} /></button>
        <Menu label={tr("Revenir à l'original")} className="btn" trigger={<>{tr("Original")} <Icon name="chevronDown" size={13} /></>} disabled={busy || (!edited && !origin)} items={back} />
        <button type="button" className="btn primary" disabled={!dirty || !job || busy || status === "saving"} onClick={() => void doSave()}>
          <Icon name="check" size={14} /> {tr("Enregistrer")}
        </button>
      </MediaBar>
      <ToolStrip label={tr("Outils de montage")} tools={tools} value={mode} disabled={busy} onPick={setMode} />
      {mode && tools.some((t) => t.id === mode) && !busy && (
        <div className={`media-opts opts-${mode}`} role="group" aria-label={tools.find((t) => t.id === mode)?.label}>
          {mode === "cut" && (
            <>
              <Slider label={tr("Début")} text={clock(edit.start)} min={0} max={duration || 1} step={0.1} value={edit.start} disabled={!duration} onChange={(v) => bound("start", v, "start")} />
              <Slider label={tr("Fin")} text={clock(end)} min={0} max={duration || 1} step={0.1} value={end} disabled={!duration} onChange={(v) => bound("end", v, "end")} />
              <button type="button" className="btn" disabled={!duration} onClick={() => bound("start", video.current?.currentTime ?? 0)}>{tr("Début ici")}</button>
              <button type="button" className="btn" disabled={!duration} onClick={() => bound("end", video.current?.currentTime ?? 0)}>{tr("Fin ici")}</button>
              <button type="button" className="btn" disabled={!isTrimmed} onClick={playExtract}><Icon name="play" size={14} /> {tr("Lire l'extrait")}</button>
              {hasEngine && <label className="media-check"><input type="checkbox" checked={edit.precise} onChange={(e) => set({ precise: e.target.checked })} /> {tr("À l'image près (plus lent)")}</label>}
              {hasEngine && job && isTrimmed && copies(job) && <span className="muted small">{tr("Début approximatif (quelques secondes)")}</span>}
              {!hasEngine && <span className="muted small">{tr("L'extrait est réencodé en temps réel (la durée de l'extrait).")}</span>}
            </>
          )}
          {mode === "speed" && (
            <div className="seg" role="group" aria-label={tr("Vitesse")}>
              {SPEEDS.map((v) => <button key={v} type="button" aria-pressed={edit.speed === v} onClick={() => set({ speed: v }, "speed")}>×{v}</button>)}
            </div>
          )}
          {mode === "sound" && (
            <>
              <Slider label={tr("Volume")} text={edit.mute ? tr("coupé") : `${edit.volume} %`} min={0} max={200} step={10} value={edit.volume} disabled={edit.mute} onChange={(v) => set({ volume: v }, "volume")} />
              <label className="media-check"><input type="checkbox" checked={edit.mute} onChange={(e) => set({ mute: e.target.checked })} /> {tr("Couper le son")}</label>
              {!edit.mute && edit.volume > 100 && <span className="muted small">{tr("Au-delà de 100 %, l'effet s'entend une fois enregistré.")}</span>}
            </>
          )}
          {mode === "filter" && (
            <>
              <div className="seg" role="group" aria-label={tr("Filtres")}>
                {VIDEO_FILTERS.map((f) => <button key={f} type="button" aria-pressed={edit.filter === f} onClick={() => set({ filter: f }, "filter")}>{FILTER_LABEL[f]()}</button>)}
              </div>
              {edit.filter !== "none" && !previewCss(edit.filter) && <span className="muted small">{tr("Cet effet se voit une fois enregistré.")}</span>}
            </>
          )}
          {mode === "size" && (
            <>
              <div className="seg" role="group" aria-label={tr("Hauteur maximale")}>
                {HEIGHTS.filter((h) => !h || !height || h < height).map((h) => <button key={h} type="button" aria-pressed={edit.maxHeight === h} onClick={() => set({ maxHeight: h }, "height")}>{h ? `${h} p` : tr("Taille d'origine")}</button>)}
              </div>
              <label className="media-check">
                {tr("Taille visée (Mo)")}
                <input className="input" type="number" inputMode="numeric" min={0} max={1024} value={edit.targetMb || ""} placeholder="—" onChange={(e) => set({ targetMb: Math.max(0, Number(e.target.value) || 0) }, "target")} />
              </label>
            </>
          )}
          {mode === "export" && (
            <>
              <button type="button" className="btn" onClick={() => void frame()}><Icon name="camera" size={14} /> {tr("Capturer l'image")}</button>
              {hasEngine && <button type="button" className="btn" disabled={!job} onClick={() => void exportGif()}>{tr("Exporter en GIF")}</button>}
              {hasEngine && <button type="button" className="btn" disabled={!job} onClick={() => void exportAudio()}>{tr("Extraire le son (MP3)")}</button>}
              <span className="muted small">{hasEngine ? tr("La vidéo ne change pas.") : tr("L'image affichée est enregistrée à côté de la vidéo.")}</span>
            </>
          )}
        </div>
      )}
      {busy && (
        <div className="media-msg small">
          <progress value={progress ?? 0} max={1} aria-label={tr("Traitement de la vidéo")} />
          <span className="muted grow" role="status">{progress === 0 && hasEngine ? tr("Préparation du moteur vidéo (environ 32 Mo au premier lancement)…") : `${Math.round((progress ?? 0) * 100)} %`}</span>
          <button type="button" className="btn" onClick={abort}>{tr("Annuler")}</button>
        </div>
      )}
      {note && (
        <div className="media-msg small" role="status">
          <span>{note.text}</span>
          {note.file && <button type="button" className="btn" onClick={() => downloadFile(note.file!, note.file!.split("/").pop()!).catch((e) => setNote({ text: errorText(e) }))}><Icon name="download" size={14} /> {tr("Télécharger")}</button>}
        </div>
      )}
      {!busy && !ext && <div className="media-msg muted small" role="status">{tr("Montage indisponible : seuls les formats mp4 et webm sont pris en charge.")}</div>}
      {!busy && ffState && !ffState.installed && (
        <div className="media-msg muted small">
          <span>{tr("Vitesse, son, filtres, GIF : ffmpeg requis.")} <Link href="/settings/?tab=system">{tr("Ouvrir les réglages")}</Link></span>
        </div>
      )}
      {!busy && !duration && <div className="media-msg muted small" role="status">{tr("Lecture de la vidéo… Si cela dure, lancez-la une fois.")}</div>}
      <div className="media-stage video-stage">
        <video ref={video} className="media-video" src={url} style={{ filter: previewCss(edit.filter) || undefined }} controls playsInline preload="metadata" onLoadedMetadata={meta} onDurationChange={() => !duration && meta()} onTimeUpdate={tick} aria-label={art.title} />
      </div>
      {job && <div className="media-foot muted small">{edited ? tr("Durée : {0} (original : {1})", clock(outSeconds(job)), clock(duration)) : tr("Durée : {0}", clock(duration))}</div>}
    </div>
  );
}
