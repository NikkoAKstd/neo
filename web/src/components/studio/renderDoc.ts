// Le dessin d'une image retouchée (`imageDoc.ts`) dans un canvas : le même code pour l'aperçu réduit et pour le fichier.

import { applyLook, hasLook, mul, type ImageDoc, type Ink, type Mark, type Mat } from "@/lib/imageDoc";
import { arrowHead } from "@/lib/imageEdit";

export type Doc = ImageDoc<HTMLCanvasElement>;
type Ctx = CanvasRenderingContext2D;

export function newCanvas(w: number, h: number): HTMLCanvasElement {
  const c = document.createElement("canvas");
  c.width = Math.max(1, Math.round(w));
  c.height = Math.max(1, Math.round(h));
  return c;
}
export const ctxOf = (c: HTMLCanvasElement): Ctx => c.getContext("2d", { willReadFrequently: true })!;

function place(x: Ctx, view: Mat, p: Pick<Ink, "m" | "clips">) {
  for (const c of p.clips) {
    x.setTransform(...mul(view, c.m));
    x.beginPath();
    x.rect(0, 0, c.w, c.h);
    x.clip();
  }
  x.setTransform(...mul(view, p.m));
}

/** Une annotation, dans le repère courant. */
export function drawMark(x: Ctx, k: Mark): void {
  x.lineCap = "round";
  x.lineJoin = "round";
  if (k.kind === "text") {
    x.font = `bold ${k.px}px sans-serif`;
    x.textAlign = "center";
    x.textBaseline = "middle";
    x.lineWidth = k.px / 7;
    x.strokeStyle = k.color === "#ffffff" ? "#000000" : "#ffffff";
    x.fillStyle = k.color;
    x.strokeText(k.text, 0, 0);
    x.fillText(k.text, 0, 0);
    return;
  }
  x.strokeStyle = k.color;
  x.fillStyle = k.color;
  x.lineWidth = k.width;
  x.beginPath();
  if (k.kind === "stroke") {
    const [p, ...rest] = k.pts;
    if (!p) return;
    if (!rest.length) {
      x.arc(p.x, p.y, k.width / 2, 0, Math.PI * 2);
      return x.fill();
    }
    x.moveTo(p.x, p.y);
    for (const q of rest) x.lineTo(q.x, q.y);
    if (k.filled) {
      x.closePath();
      x.fill();
    }
  } else {
    const { a, b } = k;
    if (k.shape === "rect") x.rect(Math.min(a.x, b.x), Math.min(a.y, b.y), Math.abs(b.x - a.x), Math.abs(b.y - a.y));
    else if (k.shape === "ellipse") x.ellipse((a.x + b.x) / 2, (a.y + b.y) / 2, Math.abs(b.x - a.x) / 2, Math.abs(b.y - a.y) / 2, 0, 0, Math.PI * 2);
    else {
      x.moveTo(a.x, a.y);
      x.lineTo(b.x, b.y);
      if (k.shape === "arrow") {
        const [p, q] = arrowHead(a, b, k.width * 5);
        x.moveTo(p.x, p.y);
        x.lineTo(b.x, b.y);
        x.lineTo(q.x, q.y);
      }
    }
  }
  x.stroke();
}

/** L'image, sa lumière et son filtre, sans les annotations, dans `w`×`h` pixels. */
export function picture(d: Doc, w: number, h: number): HTMLCanvasElement {
  const c = newCanvas(w, h);
  const x = ctxOf(c);
  x.save();
  x.imageSmoothingQuality = "high";
  place(x, [c.width / d.w, 0, 0, c.height / d.h, 0, 0], d.pose);
  x.drawImage(d.src, 0, 0);
  x.restore();
  if (hasLook(d)) {
    const px = x.getImageData(0, 0, c.width, c.height);
    applyLook(px.data, c.width, c.height, d);
    x.putImageData(px, 0, 0);
  }
  return c;
}

/** Les annotations par-dessus l'image : un filtre ne change donc jamais leur couleur. */
export function drawInk(c: HTMLCanvasElement, d: Doc): void {
  const x = ctxOf(c);
  for (const k of d.ink) {
    x.save();
    place(x, [c.width / d.w, 0, 0, c.height / d.h, 0, 0], k);
    drawMark(x, k);
    x.restore();
  }
}

/** L'image finie, dans `w`×`h` pixels. */
export function flatten(d: Doc, w = d.w, h = d.h): HTMLCanvasElement {
  const c = picture(d, w, h);
  drawInk(c, d);
  return c;
}
