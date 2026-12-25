"use client";

import { tr } from "@/lib/i18n";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Icon } from "../Icon";
import { Menu, type MenuItem } from "../Menu";
import { type Artifact } from "@/lib/artifacts";
import { fetchObjectUrl } from "@/lib/files";
import { useUnsaved } from "@/lib/useUnsaved";
import { errorText } from "@/lib/rpc";
import { baseOf, push, redo, start, trim, undo, type History } from "@/lib/history";
import { at, cropped, dragCrop, gripAt, invert, isLoop, mirror, mul, newDoc, outSize, quarter, sameDoc, tilted, withInk, type Grip, type Ink, type Mark, type Pt } from "@/lib/imageDoc";
import { FILTER_KINDS, NO_ADJUST, containRect, editedName, fitWithin, filterPixels, outputFormat, toImagePoint, usableCrop, type FilterKind, type Rect, type ShapeKind } from "@/lib/imageEdit";
import { aiEditImage, aiImageAvailable, imageServiceCall, imageServices, mediaMaxBytes, type ImageService } from "@/lib/studio";
import { useMediaSave } from "./useMediaSave";
import { MediaBar } from "./MediaBar";
import { Slider, ToolStrip, firstVersionLabel, useFirstVersion, type Tool } from "./MediaTools";
import { ctxOf, drawInk, drawMark, flatten, newCanvas, picture, type Doc } from "./renderDoc";

type Mode = "crop" | "turn" | "adjust" | "filter" | "draw" | "shape" | "text" | "size" | "ai" | "service";
/** Plus grand côté de l'aperçu (le fichier, lui, garde sa résolution). */
const VIEW_SIDE = 1600;
/** Plus grand côté de l'image envoyée au modèle (coût et poids). */
const AI_SIDE = 1536;
/** Mémoire des images que l'historique peut retenir (une retouche IA en ajoute une). */
const HISTORY_BYTES = 256 * 1024 * 1024;
const SHAPES: ShapeKind[] = ["arrow", "line", "rect", "ellipse"];
const COLORS: [string, () => string][] = [
  ["#e03131", () => tr("Rouge")],
  ["#f08c00", () => tr("Orange")],
  ["#2f9e44", () => tr("Vert")],
  ["#1971c2", () => tr("Bleu")],
  ["#111111", () => tr("Noir")],
  ["#ffffff", () => tr("Blanc")],
];
const SCALES = [100, 75, 50, 25];

const FILTER_LABEL: Record<FilterKind, () => string> = {
  grayscale: () => tr("Noir et blanc"),
  sepia: () => tr("Sépia"),
  vintage: () => tr("Vintage"),
  invert: () => tr("Négatif"),
  blur: () => tr("Flou"),
  sharpen: () => tr("Netteté"),
  vignette: () => tr("Vignette"),
};
const SHAPE_LABEL: Record<ShapeKind, () => string> = {
  arrow: () => tr("Flèche"),
  line: () => tr("Ligne"),
  rect: () => tr("Rectangle"),
  ellipse: () => tr("Ellipse"),
};

const weight = (docs: Doc[]) => [...new Set(docs.map((d) => d.src))].reduce((n, c) => n + c.width * c.height * 4, 0);

/** Une image du serveur, prête à retoucher. */
async function readPicture(path: string): Promise<Doc> {
  const url = await fetchObjectUrl(path);
  try {
    const img = new Image();
    img.src = url;
    await img.decode().catch(() => {
      throw new Error(tr("Cette image ne peut pas être lue pour l'édition."));
    });
    const { w, h } = fitWithin(img.naturalWidth, img.naturalHeight);
    const c = newCanvas(w, h);
    ctxOf(c).drawImage(img, 0, 0, w, h);
    return newDoc(c, w, h);
  } finally {
    URL.revokeObjectURL(url);
  }
}
async function toB64(c: HTMLCanvasElement): Promise<string> {
  const blob = await new Promise<Blob | null>((r) => c.toBlob(r, "image/png"));
  if (!blob) throw new Error(tr("Image illisible."));
  const buf = new Uint8Array(await blob.arrayBuffer());
  let bin = "";
  for (let i = 0; i < buf.length; i += 0x8000) bin += String.fromCharCode(...buf.subarray(i, i + 0x8000));
  return btoa(bin);
}
async function toCanvas(blob: Blob, w = 0, h = 0): Promise<HTMLCanvasElement> {
  const bmp = await createImageBitmap(blob);
  const f = w ? { w, h } : fitWithin(bmp.width, bmp.height);
  const c = newCanvas(f.w, f.h);
  ctxOf(c).drawImage(bmp, 0, 0, f.w, f.h);
  bmp.close();
  return c;
}

/**
 * L'éditeur d'image du Studio, dans un canvas du navigateur. Aucune retouche n'écrit dans les pixels de l'original
 * (`lib/imageDoc.ts`) : un filtre en remplace un autre, un réglage revient à zéro, un texte se déplace. « Enregistrer »
 * écrit un nouveau fichier à côté de l'original et une nouvelle version de l'artefact qui pointe dessus.
 */
export function ImageEditor({ art, path, onSaved, onReload }: { art: Artifact; path: string; onSaved: (a: Artifact, content: string) => void; onReload: () => void }) {
  const [first, setFirst] = useState<Doc | null>(null);
  const [err, setErr] = useState("");
  useEffect(() => {
    let live = true;
    readPicture(path)
      .then((d) => live && setFirst(d))
      .catch((e) => live && setErr(errorText(e)));
    return () => {
      live = false;
    };
  }, [path]);
  if (err) return <div className="art-error" role="alert"><Icon name="alert" size={14} /> {err}</div>;
  if (!first) return <div className="art-skeleton" aria-busy="true" />;
  return <Editor art={art} path={path} first={first} onSaved={onSaved} onReload={onReload} />;
}

function Editor({ art, path, first, onSaved, onReload }: { art: Artifact; path: string; first: Doc; onSaved: (a: Artifact, content: string) => void; onReload: () => void }) {
  const [hist, setHist] = useState<History<Doc>>(() => start(first));
  const doc = hist.cur.doc;
  const [saved, setSaved] = useState(first);
  const sent = useRef(first);
  const [mode, setMode] = useState<Mode | null>(null);
  const [crop, setCrop] = useState<Rect | null>(null);
  const [keepCorners, setKeepCorners] = useState(false);
  const [color, setColor] = useState(COLORS[0]![0]);
  const [pen, setPen] = useState(4);
  const [shape, setShape] = useState<ShapeKind>("arrow");
  const [textSize, setTextSize] = useState(6);
  const [activeText, setActiveText] = useState<number | null>(null);
  const [aiOn, setAiOn] = useState(false);
  const [aiPrompt, setAiPrompt] = useState("");
  const [aiZone, setAiZone] = useState(false);
  const [services, setServices] = useState<ImageService[]>([]);
  /** Ce qui calcule ailleurs (« ai » ou l'identifiant d'un service) : l'image ne bouge pas pendant ce temps. */
  const [working, setWorking] = useState("");
  const [msg, setMsg] = useState("");
  const [boxSize, setBoxSize] = useState({ w: 0, h: 0 });
  const box = useRef<HTMLDivElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const live = useRef<HTMLCanvasElement>(null);
  const textInput = useRef<HTMLInputElement>(null);
  const shown = useRef<{ doc: Doc; pic: HTMLCanvasElement } | null>(null);
  const mask = useRef<Extract<Mark, { kind: "stroke" }>[]>([]);
  const hold = useRef<{ id: number; from: Pt; mark?: Mark; grip?: Grip; rect?: Rect; text?: Ink } | null>(null);
  const nextId = useRef(1);
  const origin = useFirstVersion(art);
  const { status, error, save, keepMine } = useMediaSave(art, (a, content) => {
    setSaved(sent.current);
    onSaved(a, content);
  });

  useEffect(() => {
    void imageServices().then(setServices);
    void aiImageAvailable().then(setAiOn);
  }, []);

  const change = useCallback((f: (d: Doc, h: History<Doc>) => Doc, key = "") => setHist((h) => trim(push(h, f(h.cur.doc, h), key, sameDoc), weight, HISTORY_BYTES)), []);
  const framed = mode === "crop" && usableCrop(crop) && (crop.w < doc.w || crop.h < doc.h) ? crop : null;
  const dirty = !sameDoc(doc, saved) || !!framed;
  useUnsaved(dirty);
  const view = Math.min(1, VIEW_SIDE / Math.max(doc.w, doc.h));

  // L'aperçu : l'image et ses réglages ne sont recalculés que s'ils changent ; les annotations se posent dessus.
  useEffect(() => {
    const frame = requestAnimationFrame(() => {
      const c = canvas.current;
      if (!c) return;
      const was = shown.current;
      const same = was && sameDoc({ ...was.doc, ink: doc.ink, scale: doc.scale }, doc);
      const pic = same ? was.pic : picture(doc, doc.w * view, doc.h * view);
      shown.current = { doc, pic };
      c.width = pic.width;
      c.height = pic.height;
      ctxOf(c).drawImage(pic, 0, 0);
      drawInk(c, doc);
    });
    return () => cancelAnimationFrame(frame);
  }, [doc, view]);
  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const ro = new ResizeObserver(() => setBoxSize({ w: el.clientWidth, h: el.clientHeight }));
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  /** Le calque du geste en cours : le trait ou la forme sous le doigt, ou la zone à retoucher. */
  const paintLive = useCallback((marks: Mark[]) => {
    const c = live.current;
    if (!c) return;
    c.width = Math.max(1, Math.round(doc.w * view));
    c.height = Math.max(1, Math.round(doc.h * view));
    const x = ctxOf(c);
    x.setTransform(c.width / doc.w, 0, 0, c.height / doc.h, 0, 0);
    for (const k of marks) drawMark(x, k);
  }, [doc.w, doc.h, view]);
  const masking = mode === "ai" && aiZone;
  // La zone peinte ne vaut que pour l'image telle qu'elle était cadrée.
  const poseOf = useRef(doc.pose);
  useEffect(() => {
    if (poseOf.current !== doc.pose) mask.current = [];
    poseOf.current = doc.pose;
    paintLive(masking ? mask.current : []);
  }, [masking, doc.pose, paintLive]);

  const pickTool = (m: Mode | null) => {
    if (framed) change((d) => cropped(d, framed)); // le cadre affiché est celui qu'on garde
    setCrop(null);
    setMsg("");
    setActiveText(null);
    setMode(m);
  };
  const step = (f: (h: History<Doc>) => History<Doc>) => {
    if (framed) return setCrop(null);
    setHist(f);
  };
  const canUndo = hist.past.length > 0 || !!framed;

  // Ctrl+Z, Ctrl+Maj+Z, Ctrl+Y : sauf dans un champ de texte, qui a son propre historique.
  const keys = useRef<(e: KeyboardEvent) => void>(() => undefined);
  keys.current = (e) => {
    if (!(e.ctrlKey || e.metaKey) || e.altKey || working) return;
    const t = e.target as HTMLElement | null;
    if (t?.closest('textarea, select, [contenteditable="true"], input:not([type="range"]):not([type="checkbox"])')) return;
    const k = e.key.toLowerCase();
    if (k !== "z" && k !== "y") return;
    e.preventDefault();
    step(k === "y" || e.shiftKey ? redo : undo);
  };
  useEffect(() => {
    const f = (e: KeyboardEvent) => keys.current(e);
    window.addEventListener("keydown", f);
    return () => window.removeEventListener("keydown", f);
  }, []);

  // Le texte choisi : le champ, la couleur et la taille le modifient en direct.
  const chosen = doc.ink.find((k): k is Ink & { kind: "text" } => k.kind === "text" && k.id === activeText);
  const editText = (o: { text?: string; color?: string; size?: number }) => {
    const c = o.color ?? color;
    const px = Math.max(8, ((o.size ?? textSize) * Math.max(doc.w, doc.h)) / 100);
    if (chosen) {
      const id = chosen.id;
      change((d) => {
        const text = o.text ?? chosen.text;
        return { ...d, ink: text ? d.ink.map((k) => (k.kind === "text" && k.id === id ? { ...k, text, color: o.color ?? k.color, px: o.size ? px : k.px } : k)) : d.ink.filter((k) => !(k.kind === "text" && k.id === id)) };
      }, `text:${id}`);
    } else if (o.text) {
      const id = nextId.current++;
      setActiveText(id);
      change((d) => withInk(d, { kind: "text", id, text: o.text!, px, color: c }, [1, 0, 0, 1, d.w / 2, d.h / 2]), `text:${id}`);
    }
  };
  const textAt = (p: Pt) => {
    const x = canvas.current && ctxOf(canvas.current);
    if (!x) return undefined;
    return doc.ink.findLast((k): k is Ink & { kind: "text" } => {
      if (k.kind !== "text") return false;
      const q = at(invert(k.m), p);
      x.save();
      x.font = `bold ${k.px}px sans-serif`;
      const w = x.measureText(k.text).width;
      x.restore();
      return Math.abs(q.x) <= w / 2 + k.px / 2 && Math.abs(q.y) <= k.px;
    });
  };
  const moveText = (k: Ink, dx: number, dy: number, key: string) => {
    if (k.kind !== "text") return;
    const m = mul([1, 0, 0, 1, dx, dy], k.m);
    change((d) => ({ ...d, ink: d.ink.map((o) => (o.kind === "text" && o.id === k.id ? { ...o, m } : o)) }), key);
  };

  const fit = containRect(doc.w, doc.h, boxSize.w || 1, boxSize.h || 1);
  const frame = crop ?? { x: 0, y: 0, w: doc.w, h: doc.h };
  const point = (e: React.PointerEvent): Pt => {
    const r = box.current!.getBoundingClientRect();
    return toImagePoint(e.clientX - r.left, e.clientY - r.top, doc.w, doc.h, r.width, r.height);
  };
  const lineWidth = (pen * Math.max(doc.w, doc.h)) / 800;
  const down = (e: React.PointerEvent) => {
    if (hold.current || working || !(mode === "crop" || mode === "draw" || mode === "shape" || mode === "text" || masking)) return;
    const p = point(e);
    e.currentTarget.setPointerCapture(e.pointerId);
    if (mode === "crop") {
      const grip = gripAt(frame, p, 26 / fit.scale, !framed);
      hold.current = { id: e.pointerId, from: p, grip, rect: frame };
    } else if (mode === "text") {
      const hit = textAt(p);
      if (hit?.kind === "text") {
        setActiveText(hit.id);
        setColor(hit.color);
        setTextSize(Math.round((hit.px * 100) / Math.max(doc.w, doc.h)));
        hold.current = { id: e.pointerId, from: p, text: hit };
      } else if (chosen) {
        moveText(chosen, p.x - chosen.m[4], p.y - chosen.m[5], `move:${nextId.current++}`);
      } else textInput.current?.focus();
    } else {
      const mark: Mark = masking
        ? { kind: "stroke", pts: [p], color: "#e03131", width: Math.max(8, lineWidth * 3) }
        : mode === "shape"
          ? { kind: "shape", shape, a: p, b: p, color, width: lineWidth }
          : { kind: "stroke", pts: [p], color, width: lineWidth };
      hold.current = { id: e.pointerId, from: p, mark };
      if (mark.kind === "stroke") paintLive([...(masking ? mask.current : []), mark]);
    }
  };
  const move = (e: React.PointerEvent) => {
    const h = hold.current;
    if (!h || h.id !== e.pointerId) return;
    const p = point(e);
    if (h.grip && h.rect) setCrop(dragCrop(h.rect, h.grip, h.from, p, doc.w, doc.h));
    else if (h.text) moveText(h.text, p.x - h.from.x, p.y - h.from.y, `move:${h.from.x}:${h.from.y}`);
    else if (h.mark?.kind === "stroke") {
      h.mark.pts.push(p);
      paintLive([...(masking ? mask.current : []), h.mark]);
    } else if (h.mark?.kind === "shape") {
      h.mark = { ...h.mark, b: p };
      paintLive([h.mark]);
    }
  };
  const up = (e: React.PointerEvent) => {
    const h = hold.current;
    if (!h || h.id !== e.pointerId) return;
    hold.current = null;
    if (h.grip) return setCrop((r) => (usableCrop(r) ? r : null)); // un simple appui ne cadre rien
    const k = h.mark;
    if (!k || e.type === "pointercancel") return paintLive(masking ? mask.current : []);
    if (masking && k.kind === "stroke") {
      mask.current = [...mask.current, { ...k, filled: isLoop(k.pts, k.width) }];
      paintLive(mask.current);
      setMsg("");
      return;
    }
    paintLive([]);
    if (k.kind === "shape" && Math.hypot(k.b.x - k.a.x, k.b.y - k.a.y) * fit.scale < 5) return;
    change((d) => withInk(d, k));
  };

  const ask = async (who: string, run: (flat: HTMLCanvasElement) => Promise<HTMLCanvasElement>) => {
    setWorking(who);
    setMsg("");
    try {
      const out = await run(flatten(doc));
      change((d) => ({ ...newDoc(out, out.width, out.height), scale: d.scale }));
      setMsg(tr("C'est fait. « Défaire » revient à l'image d'avant."));
    } catch (e) {
      setMsg(errorText(e));
    } finally {
      setWorking("");
    }
  };
  const shrunk = (c: HTMLCanvasElement, max: number) => {
    const f = fitWithin(c.width, c.height, max);
    const o = newCanvas(f.w, f.h);
    ctxOf(o).drawImage(c, 0, 0, f.w, f.h);
    return o;
  };
  const runService = (svc: ImageService) =>
    ask(svc.id, async (flat) => {
      let b64 = await toB64(flat);
      // Un PNG trop lourd pour l'envoi : on réduit (le service rend une image de la taille reçue).
      if (b64.length > 26 * 1024 * 1024) b64 = await toB64(shrunk(flat, 2048));
      return toCanvas(await imageServiceCall(art.id, svc.id, b64));
    });
  const runAi = () => {
    if (!aiPrompt.trim()) return;
    if (masking && !mask.current.length) return setMsg(tr("Entourez ou peignez d'abord la zone à retoucher."));
    const zone = masking ? mask.current : null;
    void ask("ai", async (flat) => {
      const { width: w, height: h } = flat;
      const src = shrunk(flat, AI_SIDE);
      const painted = (cw: number, ch: number) => {
        const c = newCanvas(cw, ch);
        const x = ctxOf(c);
        x.scale(cw / w, ch / h);
        for (const k of zone ?? []) drawMark(x, k);
        return c;
      };
      const body: { prompt: string; image: string; mask?: string; marked?: string } = { prompt: aiPrompt.trim(), image: await toB64(src) };
      if (zone) {
        const m = painted(src.width, src.height);
        // `/images/edits` : transparent là où l'on retouche.
        const op = newCanvas(src.width, src.height);
        const ox = ctxOf(op);
        ox.fillStyle = "#fff";
        ox.fillRect(0, 0, op.width, op.height);
        ox.globalCompositeOperation = "destination-out";
        ox.drawImage(m, 0, 0);
        body.mask = await toB64(op);
        // `/chat/completions` : l'image avec la zone teintée.
        const mk = shrunk(src, AI_SIDE);
        const kx = ctxOf(mk);
        kx.globalAlpha = 0.5;
        kx.drawImage(m, 0, 0);
        body.marked = await toB64(mk);
      }
      const out = await aiEditImage(art.id, body);
      if (!zone) return toCanvas(out);
      // Le résultat ne remplace que la zone peinte : le reste garde la pleine résolution de l'original.
      const patch = await toCanvas(out, w, h);
      const px = ctxOf(patch);
      px.globalCompositeOperation = "destination-in";
      px.drawImage(painted(w, h), 0, 0);
      ctxOf(flat).drawImage(patch, 0, 0);
      return flat;
    });
  };

  const doSave = async () => {
    const d = framed ? cropped(doc, framed) : doc;
    if (framed) {
      change(() => d);
      setCrop(null);
    }
    sent.current = d;
    const size = outSize(d);
    const c = flatten(d, size.w, size.h);
    const fmt = outputFormat(path);
    const blob = (mime: string, q?: number) => {
      if (mime === "image/jpeg") {
        // Le JPEG n'a pas de transparence : des coins vides sortiraient noirs.
        const x = ctxOf(c);
        x.globalCompositeOperation = "destination-over";
        x.fillStyle = "#fff";
        x.fillRect(0, 0, c.width, c.height);
      }
      return new Promise<Blob | null>((r) => c.toBlob(r, mime, q));
    };
    let out = await blob(fmt.mime, 0.92);
    let ext: string = fmt.ext;
    // Un PNG trop lourd repasse en JPEG (la transparence est perdue, le dessin reste).
    if (out && out.size > (await mediaMaxBytes()) && fmt.mime === "image/png") {
      out = await blob("image/jpeg", 0.88);
      ext = "jpg";
    }
    if (out) await save(out, editedName(path, "edit", Date.now(), ext), tr("Image retouchée"));
  };
  const fromFirst = async () => {
    if (!origin) return;
    setWorking("first");
    try {
      const d = await readPicture(await origin.path());
      setCrop(null);
      change(() => d);
    } catch (e) {
      setMsg(errorText(e));
    } finally {
      setWorking("");
    }
  };

  const tools: Tool<Mode>[] = [
    { id: "crop", label: tr("Recadrer"), icon: "crop" },
    { id: "turn", label: tr("Pivoter"), icon: "rotateRight" },
    { id: "adjust", label: tr("Ajuster"), icon: "sun" },
    { id: "filter", label: tr("Filtres"), icon: "contrast" },
    { id: "draw", label: tr("Dessiner"), icon: "pencil" },
    { id: "shape", label: tr("Formes"), icon: "shape" },
    { id: "text", label: tr("Texte"), icon: "letter" },
    { id: "size", label: tr("Taille"), icon: "resize" },
    ...(services.length ? [{ id: "service" as const, label: tr("Services"), icon: "gear" as const }] : []),
    ...(aiOn ? [{ id: "ai" as const, label: tr("Retouche IA"), icon: "sparkle" as const }] : []),
  ];
  const touched = !sameDoc(doc, first);
  const back: MenuItem[] = [
    { label: tr("Annuler toutes les retouches"), icon: "undo", disabled: !touched && !framed, onSelect: () => (setCrop(null), change(() => first)) },
    ...(origin ? [{ label: firstVersionLabel(origin.version), icon: "image" as const, onSelect: () => void fromFirst() }] : []),
  ];
  const swatches = (pick: (c: string) => void, on: string) =>
    <div className="media-swatches" role="group" aria-label={tr("Couleur")}>
      {COLORS.map(([c, name]) => <button key={c} type="button" className={`media-swatch${c === on ? " on" : ""}`} style={{ background: c }} aria-label={name()} title={name()} aria-pressed={c === on} onClick={() => pick(c)} />)}
    </div>;
  const tilt = hist.cur.key === "tilt" ? (doc.tilt ?? 0) : 0;
  const setTilt = (deg: number, keep = keepCorners) => change((_, h) => tilted(baseOf(h, "tilt"), deg, keep), "tilt");
  const out = outSize(framed ? { ...doc, w: framed.w, h: framed.h } : doc);

  return (
    <div className="studio-editor media-editor">
      <MediaBar status={status} error={error} dirty={dirty} onReload={onReload} onKeep={() => void keepMine()}>
        <button type="button" className="icon-btn" disabled={!canUndo || !!working} title={tr("Défaire")} aria-label={tr("Défaire")} onClick={() => step(undo)}><Icon name="undo" size={17} /></button>
        <button type="button" className="icon-btn" disabled={!hist.next.length || !!working} title={tr("Refaire")} aria-label={tr("Refaire")} onClick={() => step(redo)}><Icon name="redo" size={17} /></button>
        <Menu label={tr("Revenir à l'original")} className="btn" trigger={<>{tr("Original")} <Icon name="chevronDown" size={13} /></>} disabled={!!working || back.every((b) => "disabled" in b && b.disabled)} items={back} />
        <button type="button" className="btn primary" disabled={!dirty || !!working || status === "saving"} onClick={() => void doSave()}>
          <Icon name="check" size={14} /> {tr("Enregistrer")}
        </button>
      </MediaBar>
      <ToolStrip label={tr("Outils de retouche")} tools={tools} value={mode} disabled={!!working} onPick={pickTool} />
      {mode && (
        <div className={`media-opts opts-${mode}`} role="group" aria-label={tools.find((t) => t.id === mode)?.label}>
          {mode === "crop" && (
            <>
              <span className="muted small">{framed ? tr("{0} × {1} px", framed.w, framed.h) : tr("Tirez un coin, ou tracez un cadre sur l'image.")}</span>
              <button type="button" className="btn" disabled={!framed} onClick={() => setCrop(null)}>{tr("Tout garder")}</button>
              <button type="button" className="btn" disabled={!framed} onClick={() => pickTool(null)}>{tr("Recadrer")}</button>
            </>
          )}
          {mode === "turn" && (
            <>
              <button type="button" className="btn" onClick={() => change((d) => quarter(d, -1))} aria-label={tr("Pivoter à gauche")} title={tr("Pivoter à gauche")}><Icon name="rotateLeft" size={16} /></button>
              <button type="button" className="btn" onClick={() => change((d) => quarter(d, 1))} aria-label={tr("Pivoter à droite")} title={tr("Pivoter à droite")}><Icon name="rotateRight" size={16} /></button>
              <button type="button" className="btn" onClick={() => change((d) => mirror(d, true))} aria-label={tr("Retourner horizontalement")} title={tr("Retourner horizontalement")}><Icon name="flipH" size={16} /></button>
              <button type="button" className="btn" onClick={() => change((d) => mirror(d, false))} aria-label={tr("Retourner verticalement")} title={tr("Retourner verticalement")}><Icon name="flipV" size={16} /></button>
              <Slider label={tr("Incliner")} text={`${tilt}°`} min={-45} max={45} value={tilt} onChange={(v) => setTilt(v)} />
              <label className="media-check"><input type="checkbox" checked={keepCorners} onChange={(e) => { setKeepCorners(e.target.checked); if (tilt) setTilt(tilt, e.target.checked); }} /> {tr("Garder l'image entière")}</label>
            </>
          )}
          {mode === "adjust" && (
            <>
              {(["brightness", "contrast", "saturation"] as const).map((k) => (
                <Slider key={k} label={k === "brightness" ? tr("Luminosité") : k === "contrast" ? tr("Contraste") : tr("Saturation")} min={-100} max={100} value={doc.adj[k]} onChange={(v) => change((d) => ({ ...d, adj: { ...d.adj, [k]: v } }), `adj:${k}`)} />
              ))}
              <button type="button" className="btn" disabled={sameDoc(doc, { ...doc, adj: NO_ADJUST })} onClick={() => change((d) => ({ ...d, adj: NO_ADJUST }))}>{tr("Remettre à zéro")}</button>
            </>
          )}
          {mode === "filter" && (
            <>
              <FilterPicker doc={doc} onPick={(kind) => change((d) => ({ ...d, filter: kind && { kind, force: kind === "blur" ? 40 : 100 } }), "filter")} />
              {doc.filter && <Slider label={tr("Intensité")} text={`${doc.filter.force} %`} min={5} max={100} step={5} value={doc.filter.force} onChange={(force) => change((d) => ({ ...d, filter: d.filter && { ...d.filter, force } }), "filter")} />}
            </>
          )}
          {mode === "draw" && (
            <>
              {swatches(setColor, color)}
              <Slider label={tr("Épaisseur")} min={1} max={16} value={pen} onChange={setPen} />
            </>
          )}
          {mode === "shape" && (
            <>
              <div className="seg" role="group" aria-label={tr("Formes")}>
                {SHAPES.map((k) => <button key={k} type="button" aria-pressed={shape === k} onClick={() => setShape(k)}>{SHAPE_LABEL[k]()}</button>)}
              </div>
              {swatches(setColor, color)}
              <Slider label={tr("Épaisseur")} min={1} max={16} value={pen} onChange={setPen} />
            </>
          )}
          {mode === "text" && (
            <>
              <input ref={textInput} className="input grow" value={chosen?.text ?? ""} placeholder={tr("Écrivez, puis glissez le texte sur l'image")} aria-label={tr("Texte à poser")} onChange={(e) => editText({ text: e.target.value })} />
              {chosen && <button type="button" className="btn" onClick={() => { setActiveText(null); textInput.current?.focus(); }}><Icon name="plus" size={14} /> {tr("Autre texte")}</button>}
              {chosen && <button type="button" className="icon-btn" aria-label={tr("Retirer ce texte")} title={tr("Retirer ce texte")} onClick={() => change((d) => ({ ...d, ink: d.ink.filter((k) => !(k.kind === "text" && k.id === chosen.id)) }))}><Icon name="trash" size={16} /></button>}
              {swatches((c) => { setColor(c); editText({ color: c }); }, color)}
              <Slider label={tr("Taille")} min={2} max={20} value={textSize} onChange={(v) => { setTextSize(v); editText({ size: v }); }} />
            </>
          )}
          {mode === "size" && (
            <>
              <div className="seg" role="group" aria-label={tr("Taille de l'image enregistrée")}>
                {SCALES.map((s) => <button key={s} type="button" aria-pressed={doc.scale === s} onClick={() => change((d) => ({ ...d, scale: s }), "scale")}>{s} %</button>)}
              </div>
              <span className="muted small">{tr("{0} × {1} px", out.w, out.h)}</span>
            </>
          )}
          {mode === "service" && (
            <>
              {services.map((sv) => <button key={sv.id} type="button" className="btn" disabled={!!working} onClick={() => void runService(sv)}>{working === sv.id ? tr("En cours…") : sv.label}</button>)}
            </>
          )}
          {mode === "ai" && (
            <>
              <input className="input grow" value={aiPrompt} maxLength={4000} placeholder={tr("Ce que vous voulez changer (ex. : remplace le ciel par un coucher de soleil)")} aria-label={tr("Consigne de retouche")} disabled={!!working} onChange={(e) => setAiPrompt(e.target.value)} />
              <label className="media-check"><input type="checkbox" checked={aiZone} disabled={!!working} onChange={(e) => setAiZone(e.target.checked)} /> {tr("Seulement une zone")}</label>
              {aiZone && <Slider label={tr("Pinceau")} min={1} max={16} value={pen} onChange={setPen} />}
              {aiZone && <button type="button" className="btn" disabled={!!working} onClick={() => { mask.current = []; paintLive([]); }}>{tr("Effacer la zone")}</button>}
              <button type="button" className="btn" disabled={!!working || !aiPrompt.trim()} onClick={runAi}>{working === "ai" ? tr("Retouche en cours…") : tr("Retoucher (payant)")}</button>
              {aiZone && <span className="muted small">{tr("Entourez la zone (l'intérieur se remplit) ou peignez-la.")}</span>}
              <span className="muted small">{tr("L'image part chez le fournisseur du modèle.")}</span>
            </>
          )}
        </div>
      )}
      {msg && <div className="media-msg small" role="status">{msg}</div>}
      <div ref={box} className={`media-stage mode-${masking || mode !== "ai" ? (mode ?? "none") : "none"}`} aria-busy={!!working} onPointerDown={down} onPointerMove={move} onPointerUp={up} onPointerCancel={up}>
        <canvas ref={canvas} className="media-canvas" role="img" aria-label={art.title} />
        <canvas ref={live} className={`media-canvas media-live${masking ? " media-mask" : ""}`} aria-hidden />
        {mode === "crop" && (
          <div className="media-crop" style={{ left: fit.x + frame.x * fit.scale, top: fit.y + frame.y * fit.scale, width: frame.w * fit.scale, height: frame.h * fit.scale }} aria-hidden>
            <i className="nw" /><i className="ne" /><i className="sw" /><i className="se" />
          </div>
        )}
      </div>
    </div>
  );
}

/** Les filtres en vignettes de l'image elle-même ; un seul à la fois, « Aucun » le retire. */
function FilterPicker({ doc, onPick }: { doc: Doc; onPick: (k: FilterKind | null) => void }) {
  const cv = useRef<Partial<Record<FilterKind | "none", HTMLCanvasElement | null>>>({});
  const { src, pose, w, h, adj } = doc;
  const plain = useMemo<Doc>(() => ({ src, pose, w, h, adj, filter: null, scale: 100, ink: [] }), [src, pose, w, h, adj]);
  useEffect(() => {
    // Après le curseur, pas pendant : les vignettes suivent dès que la main s'arrête.
    const t = setTimeout(() => {
      const s = 160 / Math.max(plain.w, plain.h);
      const small = picture(plain, plain.w * s, plain.h * s);
      const px = ctxOf(small).getImageData(0, 0, small.width, small.height);
      for (const k of ["none", ...FILTER_KINDS] as const) {
        const c = cv.current[k];
        if (!c) continue;
        c.width = small.width;
        c.height = small.height;
        const d = new ImageData(new Uint8ClampedArray(px.data), small.width, small.height);
        if (k !== "none") filterPixels(d.data, d.width, d.height, k);
        ctxOf(c).putImageData(d, 0, 0);
      }
    }, 60);
    return () => clearTimeout(t);
  }, [plain]);
  const cur = doc.filter?.kind ?? "none";
  return (
    <div className="media-filters" role="group" aria-label={tr("Filtres")}>
      {(["none", ...FILTER_KINDS] as const).map((k) => (
        <button key={k} type="button" aria-pressed={cur === k} onClick={() => onPick(k === "none" ? null : k)}>
          <canvas ref={(el) => { cv.current[k] = el; }} aria-hidden />
          <span>{k === "none" ? tr("Aucun") : FILTER_LABEL[k]()}</span>
        </button>
      ))}
    </div>
  );
}
