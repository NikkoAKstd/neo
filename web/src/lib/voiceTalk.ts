import { intlLocale, tr } from "@/lib/i18n";
// Conversation vocale : le micro (ouvert tant qu'elle dure) et la voix (le modèle de `routing.speech`, sinon celle du
// navigateur). Le son du micro ne part qu'au serveur, et seulement les phrases dites.

import { audioUrl } from "./voiceAgent";
import { apiJson } from "./api";
import { canRecord } from "./voice";
import { Ear, level, TICK } from "./voiceChat";

export type VoiceConfig = { stt_ready?: boolean; tts_ready?: boolean };
export const voiceConfig = () => apiJson<VoiceConfig>("/api/audio/voice-config");

const browserVoice = () => typeof window !== "undefined" && "speechSynthesis" in window;
/** De quoi écouter et répondre : un micro, une transcription, une voix. */
export const canTalk = (c: VoiceConfig): boolean => canRecord() && c.stt_ready === true && (c.tts_ready === true || browserVoice());

/** Un enregistrement où personne n'a parlé est recommencé : il ne grossit pas, et n'est jamais envoyé. */
const IDLE_MS = 30_000;

export type Mic = {
  /** Attend une phrase ; `null` : l'écoute a été arrêtée. */
  phrase: (on: { level: (v: number) => void; start: () => void }) => Promise<Blob | null>;
  /** Clôt la phrase en cours tout de suite, ou arrête l'écoute si rien n'a été dit. */
  finish: () => void;
  close: () => void;
};

/** À appeler dans le clic : le navigateur demande le micro, et accepte ensuite de jouer du son. */
export async function openMic(sound: AudioContext): Promise<Mic> {
  const stream = await navigator.mediaDevices.getUserMedia({ audio: { echoCancellation: true, noiseSuppression: true, autoGainControl: true } });
  const analyser = sound.createAnalyser();
  analyser.fftSize = 1024;
  sound.createMediaStreamSource(stream).connect(analyser);
  const samples = new Float32Array(analyser.fftSize);
  let end: ((send: boolean) => void) | null = null;
  let spoke = false;

  const phrase: Mic["phrase"] = (on) =>
    new Promise((resolve) => {
      const ear = new Ear();
      let rec: MediaRecorder;
      let chunks: Blob[] = [];
      let since = 0;
      const begin = () => {
        chunks = [];
        since = 0;
        rec = new MediaRecorder(stream);
        const mine = chunks;
        rec.ondataavailable = (e) => e.data.size > 0 && mine.push(e.data);
        rec.start();
      };
      const over = (send: boolean) => {
        if (!end) return;
        clearInterval(timer);
        end = null;
        const type = rec.mimeType || "audio/webm";
        const mine = chunks;
        rec.onstop = () => resolve(send ? new Blob(mine, { type }) : null);
        if (rec.state === "inactive") resolve(null);
        else rec.stop();
      };
      spoke = false;
      end = over;
      begin();
      let last = performance.now();
      const timer = setInterval(() => {
        const now = performance.now();
        const ms = now - last;
        last = now;
        since += ms;
        analyser.getFloatTimeDomainData(samples);
        const v = level(samples);
        on.level(v);
        const heard = ear.feed(v, ms);
        if (heard === "start") {
          spoke = true;
          on.start();
        } else if (heard === "end") over(true);
        else if (!ear.speaking && since > IDLE_MS) {
          rec.stop();
          begin();
        }
      }, TICK);
      // Le micro est débranché ou repris par un appel : on n'attend pas une phrase qui ne viendra pas.
      stream.getAudioTracks()[0]?.addEventListener("ended", () => over(false), { once: true });
    });

  return {
    phrase,
    finish: () => end?.(spoke),
    close: () => {
      end?.(false);
      stream.getTracks().forEach((t) => t.stop());
    },
  };
}

type Clip = { play: () => Promise<void>; stop: () => void };

async function clipOf(text: string, sound: AudioContext): Promise<Clip> {
  const r = await apiJson<{ data_url: string }>(audioUrl("speak"), { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ text }) });
  const bytes = Uint8Array.from(atob(r.data_url.slice(r.data_url.indexOf(",") + 1)), (c) => c.charCodeAt(0));
  const buffer = await sound.decodeAudioData(bytes.buffer);
  const node = sound.createBufferSource();
  node.buffer = buffer;
  node.connect(sound.destination);
  let ended: () => void = () => undefined;
  return {
    play: () =>
      new Promise<void>((resolve) => {
        ended = resolve;
        node.onended = () => resolve();
        node.start();
      }),
    stop: () => {
      node.onended = null;
      try {
        node.stop();
      } catch {
        /* jamais démarré */
      }
      ended();
    },
  };
}

function browserClip(text: string): Clip {
  const u = new SpeechSynthesisUtterance(text);
  u.lang = intlLocale();
  let ended: () => void = () => undefined;
  return {
    play: () =>
      new Promise<void>((resolve) => {
        ended = resolve;
        u.onend = u.onerror = () => resolve();
        window.speechSynthesis.speak(u);
      }),
    stop: () => {
      window.speechSynthesis.cancel();
      ended();
    },
  };
}

/** Dit des phrases l'une après l'autre ; la suivante se prépare pendant que l'on entend la précédente. */
export class Voice {
  private queue: Promise<Clip | null>[] = [];
  private playing: Clip | null = null;
  private run = 0;
  private busy = false;
  private browser: boolean;

  constructor(
    private readonly sound: AudioContext,
    server: boolean,
    /** `true` : une phrase commence. `false` : plus rien à dire. */
    private readonly onSpeaking: (on: boolean) => void,
    private readonly onError: (e: unknown) => void,
  ) {
    this.browser = !server;
    // Sur iPhone, la voix du navigateur doit avoir parlé une fois pendant le clic.
    if (this.browser && browserVoice()) window.speechSynthesis.speak(new SpeechSynthesisUtterance(""));
  }

  get active(): boolean {
    return this.busy || this.queue.length > 0;
  }

  say(text: string): void {
    const clip = this.browser
      ? Promise.resolve(browserClip(text))
      : clipOf(text, this.sound).catch((e: unknown) => {
          // La voix du serveur ne répond pas : celle du navigateur prend la suite, et on le dit une fois.
          if (!this.browser) this.onError(e);
          this.browser = browserVoice();
          return this.browser ? browserClip(text) : null;
        });
    this.queue.push(clip);
    if (!this.busy) void this.drain();
  }

  private async drain(): Promise<void> {
    const run = this.run;
    this.busy = true;
    while (this.queue.length > 0) {
      const clip = await this.queue.shift()!;
      if (run !== this.run) return;
      if (!clip) continue;
      this.playing = clip;
      this.onSpeaking(true);
      await clip.play();
      if (run !== this.run) return;
    }
    this.playing = null;
    this.busy = false;
    this.onSpeaking(false);
  }

  /** Se tait tout de suite ; ce qui attendait n'est pas dit. */
  hush(): void {
    this.run++;
    this.queue = [];
    this.playing?.stop();
    this.playing = null;
    this.busy = false;
  }
}

/** Garde l'écran allumé tant que l'on parle (téléphone) ; rend de quoi le relâcher. */
export function keepAwake(): () => void {
  let lock: { release: () => Promise<void> } | null = null;
  let off = false;
  const ask = () => {
    const w = (navigator as { wakeLock?: { request: (k: "screen") => Promise<{ release: () => Promise<void> }> } }).wakeLock;
    if (off || document.visibilityState !== "visible") return;
    void w?.request("screen").then((l) => (off ? void l.release() : (lock = l)), () => undefined);
  };
  ask();
  document.addEventListener("visibilitychange", ask);
  return () => {
    off = true;
    document.removeEventListener("visibilitychange", ask);
    void lock?.release().catch(() => undefined);
  };
}

/** Pourquoi le micro ne s'ouvre pas. */
export const micError = (): string => tr("Micro inaccessible : autorisez-le dans le navigateur.");
