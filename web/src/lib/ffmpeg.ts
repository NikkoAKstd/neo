// Le moteur ffmpeg du Studio : une iframe isolée (`sandbox="allow-scripts"`, sans interface) servie par ce serveur
// sous `/studio/ffmpeg/`, qui charge ffmpeg en WebAssembly. La WebUI lui envoie les octets de la vidéo et reçoit
// ceux du résultat (`postMessage`, `ArrayBuffer` transférés) ; rien ne sort de la machine.

import { httpOrigin } from "./api";

export type EngineEvent =
  | { event: "ready" }
  | { event: "progress"; id: number; ratio: number }
  | { event: "log"; id: number; line: string }
  | { event: "done"; id: number; data: ArrayBuffer }
  | { event: "error"; id: number; message: string };

/** Un message de la page moteur, jugé avant d'être cru (`null` : à ignorer). */
export function parseEngineMessage(raw: unknown): EngineEvent | null {
  if (!raw || typeof raw !== "object") return null;
  const o = raw as Record<string, unknown>;
  const id = typeof o.id === "number" ? o.id : 0;
  switch (o.event) {
    case "ready":
      return { event: "ready" };
    case "progress":
      return typeof o.ratio === "number" && Number.isFinite(o.ratio) ? { event: "progress", id, ratio: Math.min(1, Math.max(0, o.ratio)) } : null;
    case "log":
      return typeof o.line === "string" ? { event: "log", id, line: o.line.slice(0, 500) } : null;
    case "done":
      return o.data instanceof ArrayBuffer ? { event: "done", id, data: o.data } : null;
    case "error":
      return { event: "error", id, message: typeof o.message === "string" ? o.message.slice(0, 600) : "" };
    default:
      return null;
  }
}

/** Sans le moindre message du moteur (progression, journal) pendant ce temps : il est tenu pour mort. */
const SILENCE_MS = 120_000;

export type RunOpts = { input: ArrayBuffer; inputName: string; outputName: string; args: string[]; onProgress?: (ratio: number) => void };

export class FfmpegEngine {
  private frame: HTMLIFrameElement | null = null;
  private ready: Promise<void> | null = null;
  private next = 1;
  private job: { id: number; resolve: (b: ArrayBuffer) => void; reject: (e: Error) => void; onProgress?: (r: number) => void } | null = null;
  private lastSign = 0;
  private watchdog: ReturnType<typeof setInterval> | null = null;
  private listener = (e: MessageEvent) => {
    if (!this.frame || e.source !== this.frame.contentWindow) return;
    const ev = parseEngineMessage(e.data);
    if (!ev) return;
    this.lastSign = Date.now();
    const j = this.job;
    if (ev.event === "progress" && j && ev.id === j.id) j.onProgress?.(ev.ratio);
    else if (ev.event === "done" && j && ev.id === j.id) {
      this.job = null;
      j.resolve(ev.data);
    } else if (ev.event === "error" && j && ev.id === j.id) {
      this.job = null;
      j.reject(new Error(ev.message));
    }
  };

  /** Charge la page moteur (une fois) ; le moteur lui-même (32 Mo) se charge à la première tâche. */
  private open(): Promise<void> {
    if (this.ready) return this.ready;
    this.ready = new Promise<void>((resolve, reject) => {
      const f = document.createElement("iframe");
      f.setAttribute("sandbox", "allow-scripts");
      f.setAttribute("referrerpolicy", "no-referrer");
      f.setAttribute("aria-hidden", "true");
      f.tabIndex = -1;
      f.style.cssText = "position:fixed;width:0;height:0;border:0;visibility:hidden";
      const t = setTimeout(() => reject(new Error("The video engine did not start.")), 15000);
      const onReady = (e: MessageEvent) => {
        if (e.source !== f.contentWindow || parseEngineMessage(e.data)?.event !== "ready") return;
        window.removeEventListener("message", onReady);
        clearTimeout(t);
        resolve();
      };
      window.addEventListener("message", onReady);
      window.addEventListener("message", this.listener);
      f.src = `${httpOrigin()}/studio/ffmpeg/index.html`;
      document.body.appendChild(f);
      this.frame = f;
    });
    this.ready.catch(() => this.dispose());
    return this.ready;
  }

  async run(o: RunOpts): Promise<Uint8Array> {
    await this.open();
    if (this.job) throw new Error("busy");
    const id = this.next++;
    const done = new Promise<ArrayBuffer>((resolve, reject) => {
      this.job = { id, resolve, reject, onProgress: o.onProgress };
    });
    // Un navigateur qui tue le moteur (mémoire d'un téléphone) ne dit rien : sans signe de vie, on le dit.
    this.lastSign = Date.now();
    this.watchdog ??= setInterval(() => {
      if (this.job && Date.now() - this.lastSign > SILENCE_MS) {
        const j = this.job;
        this.dispose();
        j.reject(new Error("The video engine stopped responding (not enough memory?). Try a shorter or lighter video."));
      }
    }, 5000);
    this.frame!.contentWindow!.postMessage({ action: "run", id, input: o.input, inputName: o.inputName, outputName: o.outputName, args: o.args }, "*", [o.input]);
    return new Uint8Array(await done);
  }

  /** Arrête la tâche en cours (le moteur est rechargé à la suivante). */
  cancel(): void {
    this.frame?.contentWindow?.postMessage({ action: "cancel" }, "*");
  }

  dispose(): void {
    if (this.watchdog) clearInterval(this.watchdog);
    this.watchdog = null;
    window.removeEventListener("message", this.listener);
    this.frame?.remove();
    this.frame = null;
    this.ready = null;
    this.job?.reject(new Error("closed"));
    this.job = null;
  }
}
