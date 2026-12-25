// Montage vidéo du Studio : la construction des arguments de ffmpeg (sans DOM, testée à part). Le moteur lui-même
// (ffmpeg en WebAssembly) tourne dans une page isolée, voir `ffmpeg.ts`.

export type VideoFilter = "none" | "grayscale" | "sepia" | "blur" | "sharpen" | "vignette" | "negate";
export const VIDEO_FILTERS: VideoFilter[] = ["none", "grayscale", "sepia", "blur", "sharpen", "vignette", "negate"];
export const SPEEDS = [0.25, 0.5, 0.75, 1, 1.25, 1.5, 2, 3, 4];
export const HEIGHTS = [0, 1080, 720, 480, 360];

export type VideoJob = {
  /** Extension du fichier d'origine (`mp4` ou `webm`) : le format de sortie la garde. */
  ext: "mp4" | "webm";
  start: number;
  end: number;
  duration: number;
  /** Découpe à l'image près (réencode) plutôt qu'à la prochaine image clé (sans réencodage, instantané). */
  precise: boolean;
  speed: number;
  mute: boolean;
  /** Volume en pourcents (100 = inchangé). */
  volume: number;
  filter: VideoFilter;
  /** Hauteur maximale en pixels (0 : inchangée). */
  maxHeight: number;
  /** Taille visée en Mo (0 : qualité constante). */
  targetMb: number;
};

export const NO_JOB: Omit<VideoJob, "ext" | "duration" | "start" | "end"> = { precise: false, speed: 1, mute: false, volume: 100, filter: "none", maxHeight: 0, targetMb: 0 };

export type Plan = { args: string[]; inputName: string; outputName: string; /** Durée de la sortie (secondes), pour la barre de progression. */ outSeconds: number };

const FILTER_GRAPH: Record<Exclude<VideoFilter, "none">, string> = {
  grayscale: "hue=s=0",
  sepia: "colorchannelmixer=.393:.769:.189:0:.349:.686:.168:0:.272:.534:.131",
  blur: "boxblur=4:1",
  sharpen: "unsharp=5:5:1.0:5:5:0.0",
  vignette: "vignette=PI/4",
  negate: "negate",
};

/** Une vitesse de 0,25 à 4 en une suite de `atempo` (chacun accepte de 0,5 à 2). */
export function atempoChain(speed: number): string[] {
  const out: string[] = [];
  let s = speed;
  while (s > 2) {
    out.push("atempo=2");
    s /= 2;
  }
  while (s < 0.5) {
    out.push("atempo=0.5");
    s *= 2;
  }
  if (Math.abs(s - 1) > 1e-6) out.push(`atempo=${+s.toFixed(4)}`);
  return out;
}

const num = (n: number) => String(+n.toFixed(3));

/** Les filtres vidéo de la tâche (vitesse, effet, réduction), dans l'ordre d'application. */
function videoFilters(j: VideoJob): string[] {
  const vf: string[] = [];
  if (j.speed !== 1) vf.push(`setpts=PTS/${num(j.speed)}`);
  if (j.filter !== "none") vf.push(FILTER_GRAPH[j.filter]);
  if (j.maxHeight > 0) vf.push(`scale=-2:'min(ih,${Math.round(j.maxHeight)})'`);
  return vf;
}

function audioFilters(j: VideoJob): string[] {
  const af = atempoChain(j.speed);
  if (j.volume !== 100) af.push(`volume=${num(j.volume / 100)}`);
  return af;
}

/** L'extrait à lire. `-t` se place avant `-i` : il compte en secondes de l'original, quelle que soit la vitesse. */
function seek(j: VideoJob): string[] {
  const a: string[] = [];
  if (j.start > 0.05) a.push("-ss", num(j.start));
  if (j.end < j.duration - 0.05) a.push("-t", num(j.end - j.start));
  a.push("-i", `in.${j.ext}`);
  return a;
}

export const trimmed = (j: Pick<VideoJob, "start" | "end" | "duration">): boolean => j.start > 0.05 || j.end < j.duration - 0.05;
/** Durée du résultat, en secondes. */
export const outSeconds = (j: Pick<VideoJob, "start" | "end" | "speed">): number => Math.max(0.1, (j.end - j.start) / j.speed);
/** La vidéo est-elle copiée telle quelle (découpe instantanée, calée sur une image clé) ? */
export const copies = (j: VideoJob): boolean => !(trimmed(j) && j.precise) && !videoFilters(j).length && j.targetMb <= 0;

/** Déplace le début ou la fin de l'extrait ; l'autre borne recule si l'on passe de l'autre côté. */
export function moveBound([s, e]: [number, number], which: "start" | "end", v: number, duration: number, gap = 0.2): [number, number] {
  if (duration <= gap) return [0, duration];
  if (which === "start") {
    const n = Math.min(Math.max(0, v), duration - gap);
    return [n, n + gap > e ? duration : e];
  }
  const n = Math.max(gap, Math.min(duration, v));
  return [n - gap < s ? 0 : s, n];
}

/** Les arguments de ffmpeg pour un montage : même format que l'original, sans réencoder ce qui n'est pas touché. */
export function planEdit(j: VideoJob): Plan {
  const seconds = outSeconds(j);
  const vf = videoFilters(j);
  const af = audioFilters(j);
  const reVideo = !copies(j);
  const reAudio = !j.mute && (reVideo && j.speed !== 1 ? true : af.length > 0);
  const args = seek(j);
  if (vf.length) args.push("-vf", vf.join(","));
  if (!reVideo) args.push("-c:v", "copy");
  else if (j.ext === "mp4") args.push("-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p");
  else args.push("-c:v", "libvpx", "-deadline", "realtime", "-cpu-used", "5");
  if (reVideo) {
    if (j.targetMb > 0) {
      const kbps = Math.max(100, Math.floor((j.targetMb * 8192) / seconds - (j.mute ? 0 : 96)));
      args.push("-b:v", `${kbps}k`, "-maxrate", `${Math.round(kbps * 1.5)}k`, "-bufsize", `${kbps * 2}k`);
    } else args.push(...(j.ext === "mp4" ? ["-crf", "23"] : ["-crf", "10", "-b:v", "2M"]));
  }
  if (j.mute) args.push("-an");
  else if (reAudio || (reVideo && j.ext === "webm")) {
    if (af.length) args.push("-af", af.join(","));
    args.push(...(j.ext === "mp4" ? ["-c:a", "aac", "-b:a", "128k"] : ["-c:a", "libopus", "-b:a", "96k"]));
  } else args.push("-c:a", "copy");
  if (!reVideo) args.push("-avoid_negative_ts", "make_zero");
  if (j.ext === "mp4") args.push("-movflags", "+faststart");
  const outputName = `out.${j.ext}`;
  args.push(outputName);
  return { args, inputName: `in.${j.ext}`, outputName, outSeconds: seconds };
}

/** Un GIF animé de l'extrait (largeur 480 au plus, 12 images par seconde, palette calculée). */
export function planGif(j: VideoJob, width = 480, fps = 12): Plan {
  const vf = [...videoFilters({ ...j, maxHeight: 0 }), `fps=${fps}`, `scale='min(iw,${width})':-2:flags=lanczos`, "split[a][b]", "[a]palettegen[p]", "[b][p]paletteuse"];
  const args = seek(j);
  args.push("-an", "-vf", vf.join(","), "-loop", "0", "out.gif");
  return { args, inputName: `in.${j.ext}`, outputName: "out.gif", outSeconds: outSeconds(j) };
}

/** Le son seul, en MP3. */
export function planAudio(j: VideoJob): Plan {
  const af = audioFilters(j);
  const args = seek(j);
  args.push("-vn");
  if (af.length) args.push("-af", af.join(","));
  args.push("-c:a", "libmp3lame", "-b:a", "128k", "out.mp3");
  return { args, inputName: `in.${j.ext}`, outputName: "out.mp3", outSeconds: outSeconds(j) };
}

/** Le format d'un fichier vidéo d'après son nom (`null` : ni mp4 ni webm). */
export function videoExt(path: string): "mp4" | "webm" | null {
  const m = /\.(mp4|webm)$/i.exec(path);
  return m ? (m[1]!.toLowerCase() as "mp4" | "webm") : null;
}

/** Vrai quand la tâche change quelque chose par rapport à l'original (« à l'image près » seul ne change rien). */
export function changes(j: VideoJob): boolean {
  return trimmed(j) || j.speed !== 1 || j.mute || j.volume !== 100 || j.filter !== "none" || j.maxHeight > 0 || j.targetMb > 0;
}

/** Au-delà, un GIF pèse des dizaines de Mo et fait tomber le navigateur. */
export const GIF_MAX_SECONDS = 60;

/** L'effet montré sur le lecteur avant tout calcul (`""` : il ne se voit qu'une fois enregistré). */
export function previewCss(f: VideoFilter): string {
  return { none: "", grayscale: "grayscale(1)", sepia: "sepia(1)", blur: "blur(3px)", negate: "invert(1)", sharpen: "", vignette: "" }[f];
}
