import { tr } from "./i18n";
import { apiJson, apiFetch, HttpError } from "./api";
import type { Artifact } from "./artifacts";

// Le Studio : les éditeurs embarqués dans la WebUI (voir docs/web/studio.md).
// Ce module ne touche pas au DOM : le protocole d'embarquement de draw.io (messages JSON échangés avec l'iframe),
// l'URL de l'éditeur et l'écriture des versions. L'iframe est isolée (`sandbox="allow-scripts"`, origine opaque) :
// tout ce qu'elle envoie est donc une entrée non fiable, jugée ici avant d'être crue.

/** Plus gros message accepté de l'iframe (octets de texte). Un diagramme fait au plus 1 Mio côté serveur. */
export const MAX_MESSAGE = 4 * 1024 * 1024;
/** Plus gros aperçu envoyé au serveur (base64). */
export const MAX_PREVIEW_B64 = 700 * 1024;

export type DrawioEvent =
  | { event: "init" }
  | { event: "load" }
  | { event: "autosave"; xml: string }
  | { event: "save"; xml: string }
  | { event: "export"; format: string; data: string }
  | { event: "exit" };

/** Ce que l'iframe a envoyé, s'il s'agit d'un message connu et bien formé ; sinon `null`. */
export function parseDrawioMessage(raw: unknown): DrawioEvent | null {
  if (typeof raw !== "string" || raw.length > MAX_MESSAGE) return null;
  let v: unknown;
  try {
    v = JSON.parse(raw);
  } catch {
    return null;
  }
  if (!v || typeof v !== "object") return null;
  const o = v as Record<string, unknown>;
  switch (o.event) {
    case "init":
    case "load":
    case "exit":
      return { event: o.event };
    case "autosave":
    case "save":
      return typeof o.xml === "string" ? { event: o.event, xml: o.xml } : null;
    case "export":
      return typeof o.data === "string" ? { event: "export", format: typeof o.format === "string" ? o.format : "", data: o.data } : null;
    default:
      return null;
  }
}

/** Le PNG (base64, sans l'en-tête `data:`) d'un export, s'il est de taille raisonnable. */
export function pngOfExport(data: string): string | null {
  const b64 = /^data:image\/png;base64,([A-Za-z0-9+/=]+)$/.exec(data)?.[1];
  return b64 && b64.length <= MAX_PREVIEW_B64 ? b64 : null;
}

export type DrawioOptions = { lang: string; dark: boolean; mobile: boolean };

/** L'adresse de l'éditeur : hors ligne, sans bouton d'enregistrement ni de sortie, protocole JSON. */
export function drawioUrl(base: string, o: DrawioOptions): string {
  const p = new URLSearchParams({
    embed: "1",
    proto: "json",
    offline: "1",
    stealth: "1",
    spin: "1",
    lang: o.lang,
    ui: o.mobile ? "min" : "atlas",
    dark: o.dark ? "1" : "0",
    noSaveBtn: "1",
    noExitBtn: "1",
    saveAndExit: "0",
    libraries: "0",
  });
  return `${base}/studio/drawio/index.html?${p.toString()}`;
}

/**
 * Le côté « page » du dialogue avec draw.io. `post` envoie un message à l'iframe ; `receive` reçoit ce qu'elle
 * envoie (déjà filtré par source). Une modification (`autosave`/`save`) est rendue par `onChange`.
 */
export class DrawioBridge {
  private ready = false;
  private xml: string;
  private waiting: ((png: string | null) => void) | null = null;
  constructor(
    initialXml: string,
    private post: (msg: object) => void,
    private onChange: (xml: string) => void,
    private onReady: () => void = () => {},
  ) {
    this.xml = initialXml;
  }

  /** Le dernier XML connu (celui chargé, puis celui des modifications). */
  get current(): string {
    return this.xml;
  }

  receive(raw: unknown): void {
    const ev = parseDrawioMessage(raw);
    if (!ev) return;
    switch (ev.event) {
      case "init":
        this.post({ action: "load", xml: this.xml, autosave: 1 });
        return;
      case "load":
        if (!this.ready) {
          this.ready = true;
          this.onReady();
        }
        return;
      case "autosave":
      case "save":
        // Avant `load`, l'éditeur peut renvoyer un document vide : on ne l'écrase pas.
        if (!this.ready) return;
        if (ev.xml !== this.xml) {
          this.xml = ev.xml;
          this.onChange(ev.xml);
        }
        return;
      case "export": {
        const w = this.waiting;
        this.waiting = null;
        w?.(ev.format === "png" || ev.format === "" ? pngOfExport(ev.data) : null);
        return;
      }
    }
  }

  /** Demande l'aperçu PNG ; rend `null` si l'éditeur ne répond pas à temps ou si l'image est trop grosse. */
  exportPng(timeoutMs = 4000): Promise<string | null> {
    if (!this.ready) return Promise.resolve(null);
    return new Promise((resolve) => {
      const t = setTimeout(() => {
        this.waiting = null;
        resolve(null);
      }, timeoutMs);
      this.waiting = (png) => {
        clearTimeout(t);
        resolve(png);
      };
      this.post({ action: "export", format: "png", scale: 1, border: 10 });
    });
  }
}

// --- API -------------------------------------------------------------------------------------------------------

export type EditorId = "drawio" | "mermaid" | "excalidraw" | "ffmpeg";
export type DrawioState = { wanted: string; installed: string | null; state: "idle" | "installing" | "failed"; error: string | null };
export type EditorState = DrawioState;
export const editorState = async (id: EditorId): Promise<EditorState> => (await apiJson<Record<EditorId, EditorState>>("/api/studio"))[id];
export const drawioState = (): Promise<DrawioState> => editorState("drawio");

// --- Excalidraw et Mermaid : pages hôtes écrites par Neo (crates/server/assets/studio/) ----------------------

/** Un message d'une page hôte (JSON texte) : jugé ici avant d'être cru. */
export type HostEvent =
  | { event: "ready" }
  | { event: "loaded" }
  | { event: "change"; scene: string }
  | { event: "export"; data: string }
  | { event: "rendered"; id: number }
  | { event: "error"; id: number; message: string };

export function parseHostMessage(raw: unknown): HostEvent | null {
  if (typeof raw !== "string" || raw.length > MAX_MESSAGE) return null;
  let v: unknown;
  try {
    v = JSON.parse(raw);
  } catch {
    return null;
  }
  if (!v || typeof v !== "object") return null;
  const o = v as Record<string, unknown>;
  switch (o.event) {
    case "ready":
      return { event: "ready" };
    case "loaded":
      return { event: "loaded" };
    case "change":
      return typeof o.scene === "string" ? { event: "change", scene: o.scene } : null;
    case "export":
      return typeof o.data === "string" ? { event: "export", data: o.data } : null;
    case "rendered":
      return typeof o.id === "number" ? { event: "rendered", id: o.id } : null;
    case "error":
      return typeof o.id === "number" ? { event: "error", id: o.id, message: typeof o.message === "string" ? o.message.slice(0, 2000) : "" } : null;
    default:
      return null;
  }
}

/** L'adresse d'une page hôte (`/studio/<éditeur>/index.html`). */
export const hostUrl = (base: string, editor: "mermaid" | "excalidraw") => `${base}/studio/${editor}/index.html`;

/**
 * Le côté « page » du dialogue avec Excalidraw : la scène est chargée dès que la page est prête ; une modification
 * (`change`, déjà dédoublonnée par l'hôte) est rendue par `onChange`.
 */
export class ExcalidrawBridge {
  private ready = false;
  private loaded = false;
  private scene: string;
  private waiting: ((png: string | null) => void) | null = null;
  constructor(
    initialScene: string,
    private opts: { dark: boolean; lang: string },
    private post: (msg: object) => void,
    private onChange: (scene: string) => void,
    private onLoaded: () => void = () => {},
  ) {
    this.scene = initialScene;
  }

  get current(): string {
    return this.scene;
  }

  receive(raw: unknown): void {
    const ev = parseHostMessage(raw);
    if (!ev) return;
    switch (ev.event) {
      case "ready":
        if (!this.ready) {
          this.ready = true;
          this.post({ action: "load", scene: this.scene, dark: this.opts.dark, lang: this.opts.lang });
        }
        return;
      case "loaded":
        if (this.ready && !this.loaded) {
          this.loaded = true;
          this.onLoaded();
        }
        return;
      case "change":
        if (!this.ready || ev.scene === this.scene) return;
        this.scene = ev.scene;
        this.onChange(ev.scene);
        return;
      case "export": {
        const w = this.waiting;
        this.waiting = null;
        w?.(pngOfExport(ev.data));
        return;
      }
      default:
        return;
    }
  }

  /** Demande l'aperçu PNG ; rend `null` si l'éditeur ne répond pas à temps ou si l'image est trop grosse. */
  exportPng(timeoutMs = 4000): Promise<string | null> {
    if (!this.ready) return Promise.resolve(null);
    return new Promise((resolve) => {
      const t = setTimeout(() => {
        this.waiting = null;
        resolve(null);
      }, timeoutMs);
      this.waiting = (png) => {
        clearTimeout(t);
        resolve(png);
      };
      this.post({ action: "export" });
    });
  }
}

export type SaveOpts = { baseVersion: number; studio?: boolean; preview?: string | null; note?: string };

/** Écrit une version. `conflict` : l'agent (ou une autre personne) a écrit entre-temps (HTTP 409). */
export async function saveStudio(id: string, content: string, o: SaveOpts): Promise<{ artifact: Artifact } | { conflict: string }> {
  try {
    const r = await apiJson<{ artifact: Artifact }>(`/api/artifacts/${encodeURIComponent(id)}/content`, {
      method: "PUT",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ content, note: o.note ?? "", base_version: o.baseVersion, studio: o.studio ?? true, ...(o.preview ? { preview: o.preview } : {}) }),
    });
    return { artifact: r.artifact };
  } catch (e) {
    if (e instanceof HttpError && e.status === 409) return { conflict: e.message };
    throw e;
  }
}

/** Règle qui peut modifier l'artefact (propriétaire et administrateurs). */
export async function setEditableBy(id: string, editableBy: "owner" | "anyone"): Promise<Artifact> {
  const r = await apiJson<{ artifact: Artifact }>(`/api/artifacts/${encodeURIComponent(id)}`, {
    method: "PATCH",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ editable_by: editableBy }),
  });
  return r.artifact;
}

/** L'aperçu PNG de la version courante, lu avec le jeton (`blob:`), ou `null` s'il n'y en a pas. */
export async function fetchPreview(id: string): Promise<string | null> {
  const res = await apiFetch(`/api/artifacts/${encodeURIComponent(id)}/preview`);
  if (res.status === 404) return null;
  if (!res.ok) throw new HttpError(`HTTP ${res.status}`, res.status, null);
  return URL.createObjectURL(await res.blob());
}

let mediaLimit: Promise<number> | null = null;
/** La taille maximale d'un média du Studio (octets), réglée par `media.studio.max_mb` ; 10 Mio si le serveur ne la dit pas. */
export function mediaMaxBytes(): Promise<number> {
  mediaLimit ??= apiJson<{ media_max_bytes?: number }>("/api/studio").then((r) => r.media_max_bytes ?? 10 * 1024 * 1024).catch(() => 10 * 1024 * 1024);
  return mediaLimit;
}

export type ImageService = { id: string; label: string };
let svcList: Promise<ImageService[]> | null = null;
/** Les services d'image auto-hébergés déclarés par l'administrateur (`media.studio.services`). */
export function imageServices(): Promise<ImageService[]> {
  svcList ??= apiJson<{ services?: ImageService[] }>("/api/studio").then((r) => r.services ?? []).catch(() => []);
  return svcList;
}

/** Envoie l'image (PNG base64) à un service déclaré ; rend l'image obtenue. */
export async function imageServiceCall(id: string, service: string, image: string): Promise<Blob> {
  const res = await apiFetch(`/api/artifacts/${encodeURIComponent(id)}/image-service`, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ service, image }) });
  if (!res.ok) {
    let msg = "";
    try {
      const j = (await res.json()) as { detail?: string; error?: string };
      msg = j.detail ?? j.error ?? "";
    } catch {
      /* corps non JSON */
    }
    throw new Error(msg || tr("Le service a échoué (HTTP {0}).", res.status));
  }
  return res.blob();
}

let aiFlag: Promise<boolean> | null = null;
/** Le serveur peut-il retoucher une image par IA (`routing.image` utilisable) ? */
export function aiImageAvailable(): Promise<boolean> {
  aiFlag ??= apiJson<{ ai_image?: boolean }>("/api/studio").then((r) => r.ai_image === true).catch(() => false);
  return aiFlag;
}

export type AiEdit = { prompt: string; image: string; mask?: string; marked?: string };

/** Retouche une image par IA (payant, côté fournisseur) : rend l'image obtenue. `image`, `mask`, `marked` : PNG en base64. */
export async function aiEditImage(id: string, o: AiEdit): Promise<Blob> {
  const res = await apiFetch(`/api/artifacts/${encodeURIComponent(id)}/ai-edit`, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(o) });
  if (!res.ok) {
    let msg = "";
    try {
      const j = (await res.json()) as { detail?: string; error?: string };
      msg = j.detail ?? j.error ?? "";
    } catch {
      /* corps non JSON */
    }
    throw new Error(msg || tr("La retouche a échoué (HTTP {0}).", res.status));
  }
  return res.blob();
}

/** Range l'aperçu PNG (base64) d'une version, si c'est encore la version courante. */
export const savePreview = (id: string, version: number, png: string) =>
  apiJson<{ ok: boolean }>(`/api/artifacts/${encodeURIComponent(id)}/preview`, { method: "PUT", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ version, png }) });
