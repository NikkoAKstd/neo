import { LIVE_PRELUDE } from "./artifactLive";
import { decimal } from "./numbers";
import { tr } from "@/lib/i18n";
import { apiJson } from "./api";

// Les artefacts : les livrables que l'agent produit avec l'outil `artifact` (document, page HTML, image SVG,
// code, texte), versionnés par le serveur (`/api/artifacts`). Ce module ne touche pas au DOM : l'API, la
// lecture d'un résultat d'outil et le document isolé d'une page HTML.

export const ARTIFACT_TOOL = "artifact";
/** Les outils dont le résultat porte un artefact : `artifact`, la génération de vidéos et d'images, et les captures du navigateur (qui publient leur fichier). */
export const ARTIFACT_TOOLS: readonly string[] = [ARTIFACT_TOOL, "video_generate", "image_generate", "browser"];

export type ArtifactKind = "markdown" | "html" | "svg" | "code" | "text" | "diagram" | "mermaid" | "excalidraw" | "video" | "image";
export const KINDS: ArtifactKind[] = ["markdown", "html", "svg", "code", "text", "diagram", "mermaid", "excalidraw", "video", "image"];
/** Les types que le Studio sait éditer (draw.io pour un diagramme ; éditeurs de texte pour le reste). */
export const STUDIO_KINDS: readonly string[] = ["diagram", "mermaid", "excalidraw", "markdown", "text", "code", "image", "video"];
export const hasStudio = (kind: string): boolean => STUDIO_KINDS.includes(kind);
/** Vidéo ou image générée : l'artefact renvoie à un fichier de l'espace de travail (son contenu est le chemin). */
export const isMedia = (kind: string): boolean => kind === "video" || kind === "image";

export type Artifact = {
  id: string;
  profile: string;
  owner: string | null;
  session_id: string | null;
  title: string;
  kind: ArtifactKind;
  language: string;
  version: number;
  size: number;
  created_at: number;
  updated_at: number;
  /** Dossier d'artefacts (un niveau) ; null : à la racine. */
  folder_id: string | null;
  /** Projet auquel l'artefact est rattaché ; null : aucun. */
  project_id: string | null;
  /** Qui peut le modifier : son propriétaire (et les administrateurs) ou tous ceux qui le voient. */
  editable_by: "owner" | "anyone";
};

export type ArtifactFolder = { id: string; profile: string; owner: string | null; name: string; created_at: number; count: number };

export type ArtifactVersion = { version: number; content: string; note: string; author: string; created_at: number };
export type VersionInfo = { version: number; note: string; author: string; size: number; created_at: number };

export function kindLabel(k: string): string {
  switch (k) {
    case "markdown":
      return tr("Document");
    case "html":
      return tr("Page HTML");
    case "svg":
      return tr("Image SVG");
    case "code":
      return tr("Code");
    case "diagram":
      return tr("Diagramme");
    case "mermaid":
      return tr("Diagramme Mermaid");
    case "excalidraw":
      return tr("Dessin Excalidraw");
    case "video":
      return tr("Vidéo");
    case "image":
      return tr("Image");
    default:
      return tr("Texte");
  }
}

/** Extension du fichier téléchargé. */
const EXT: Record<string, string> = {
  rust: "rs", python: "py", typescript: "ts", ts: "ts", tsx: "tsx", javascript: "js", js: "js", jsx: "jsx",
  bash: "sh", sh: "sh", shell: "sh", go: "go", java: "java", kotlin: "kt", c: "c", cpp: "cpp", "c++": "cpp",
  csharp: "cs", "c#": "cs", ruby: "rb", php: "php", swift: "swift", sql: "sql", yaml: "yaml", yml: "yml",
  json: "json", toml: "toml", css: "css", scss: "scss", html: "html", xml: "xml", lua: "lua", r: "r",
  dockerfile: "Dockerfile", makefile: "mk", csv: "csv",
};

export function extensionOf(a: Pick<Artifact, "kind" | "language">): string {
  switch (a.kind) {
    case "markdown":
      return "md";
    case "html":
      return "html";
    case "svg":
      return "svg";
    case "diagram":
      return "drawio";
    case "mermaid":
      return "mmd";
    case "excalidraw":
      return "excalidraw";
    case "code":
      return EXT[a.language.toLowerCase()] ?? (a.language.match(/^[a-z0-9]{1,8}$/) ? a.language : "txt");
    default:
      return "txt";
  }
}

/** Nom de fichier sûr tiré du titre (accents retirés, rien qui sorte d'un nom simple). */
export function fileName(a: Pick<Artifact, "title" | "kind" | "language">): string {
  const base =
    a.title
      .normalize("NFD")
      .replace(/[̀-ͯ]/g, "")
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-+|-+$/g, "")
      .slice(0, 60) || "artefact";
  const ext = extensionOf(a);
  return ext === "Dockerfile" ? ext : `${base}.${ext}`;
}

export function mimeOf(kind: string): string {
  return kind === "html" ? "text/html" : kind === "svg" ? "image/svg+xml" : kind === "diagram" ? "application/vnd.jgraph.mxfile" : kind === "excalidraw" ? "application/json" : kind === "markdown" ? "text/markdown" : "text/plain";
}

/** Langage de coloration pour la vue « source ». */
export function sourceLang(a: Pick<Artifact, "kind" | "language">): string | null {
  if (a.kind === "html") return "xml";
  if (a.kind === "svg" || a.kind === "diagram") return "xml";
  if (a.kind === "markdown") return "markdown";
  if (a.kind === "excalidraw") return "json";
  if (a.kind === "code") return a.language || null;
  return null;
}

/**
 * Politique imposée à une page HTML : aucun accès réseau (ni script, ni image, ni police, ni requête externe),
 * seulement le code et les styles en ligne. Posée en tête du document, avant tout ce que l'agent a écrit.
 */
export const SANDBOX_CSP =
  "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; media-src data: blob:; connect-src 'none'; form-action 'none'; base-uri 'none'";

/** Le document donné à l'iframe (`srcdoc`, bac à sable sans `allow-same-origin`). */
export function sandboxDoc(content: string, kind: "html" | "svg"): string {
  const meta = `<meta http-equiv="Content-Security-Policy" content="${SANDBOX_CSP}">`;
  if (kind === "svg") {
    return `<!doctype html><html><head>${meta}<style>html,body{margin:0;height:100%;display:grid;place-items:center;background:transparent}svg{max-width:100%;max-height:100vh;height:auto}</style></head><body>${content}</body></html>`;
  }
  // La politique doit précéder TOUT le reste (un script placé avant <head> s'exécuterait sans elle) : elle ouvre
  // le document, juste après le doctype ; les <html> et <head> de la page se fondent ensuite dans ceux implicites.
  const body = content.replace(/^\s*(<!--[\s\S]*?-->\s*)*<!doctype[^>]*>/i, "");
  return `<!doctype html>${meta}${LIVE_PRELUDE}${body}`;
}

/** Ce que rend l'outil (`{ok, action, artifact}`), que le résultat soit un texte JSON ou déjà un objet. */
export function parseToolResult(result: unknown): { action: string; artifact: Pick<Artifact, "id" | "title" | "kind" | "language" | "version" | "size"> } | null {
  let v: unknown = result;
  if (v && typeof v === "object" && typeof (v as { output?: unknown }).output === "string") v = (v as { output: string }).output;
  if (typeof v === "string") {
    try {
      v = JSON.parse(v);
    } catch {
      return null;
    }
  }
  if (!v || typeof v !== "object") return null;
  const o = v as { action?: unknown; artifact?: unknown };
  const a = o.artifact as Record<string, unknown> | undefined;
  if (!a || typeof a.id !== "string" || typeof a.title !== "string") return null;
  return {
    // Un outil de génération ne dit pas `action` : il a créé l'artefact.
    action: typeof o.action === "string" ? o.action : "create",
    artifact: {
      id: a.id,
      title: a.title,
      kind: (KINDS.includes(a.kind as ArtifactKind) ? a.kind : "text") as ArtifactKind,
      language: typeof a.language === "string" ? a.language : "",
      version: typeof a.version === "number" ? a.version : 1,
      size: typeof a.size === "number" ? a.size : 0,
    },
  };
}

/** Ce que l'appel en cours annonce (avant le résultat) : le titre et l'action, pour la carte. */
export function pendingOf(args: unknown): { action: string; title: string; kind: string } {
  const a = (args && typeof args === "object" ? args : {}) as Record<string, unknown>;
  return {
    action: typeof a.action === "string" ? a.action : "",
    title: typeof a.title === "string" ? a.title : "",
    kind: typeof a.kind === "string" ? a.kind : "",
  };
}

export function sizeLabel(bytes: number): string {
  if (bytes < 1024) return tr("{0} o", bytes);
  if (bytes < 1024 * 1024) return tr("{0} Ko", decimal(bytes / 1024, bytes < 10240 ? 1 : 0));
  if (bytes < 1024 ** 3) return tr("{0} Mo", decimal(bytes / 1024 / 1024));
  return tr("{0} Go", decimal(bytes / 1024 ** 3));
}

// --- API -------------------------------------------------------------------------------------------------

/** `folder` / `project` : un identifiant, ou `none` (« sans dossier » / « sans projet »). */
export type ListFilter = { profile?: string; session?: string; kind?: string; q?: string; limit?: number; folder?: string; project?: string };

export async function listArtifacts(f: ListFilter = {}): Promise<Artifact[]> {
  const p = new URLSearchParams();
  for (const [k, v] of Object.entries(f)) if (v !== undefined && v !== "") p.set(k, String(v));
  const qs = p.toString();
  const r = await apiJson<{ artifacts: Artifact[] }>(`/api/artifacts${qs ? `?${qs}` : ""}`);
  return r.artifacts;
}

/** `can_edit` / `can_share` : ce que cette personne peut faire de l'artefact (le Studio s'ouvre en édition ou non). */
export async function getArtifact(id: string, version?: number): Promise<{ artifact: Artifact; version: ArtifactVersion; can_edit?: boolean; can_share?: boolean; handed_from?: string | null }> {
  return apiJson(`/api/artifacts/${encodeURIComponent(id)}${version ? `?version=${version}` : ""}`);
}

export async function listVersions(id: string): Promise<VersionInfo[]> {
  const r = await apiJson<{ versions: VersionInfo[] }>(`/api/artifacts/${encodeURIComponent(id)}/versions`);
  return r.versions;
}

export async function renameArtifact(id: string, title: string): Promise<Artifact> {
  const r = await apiJson<{ artifact: Artifact }>(`/api/artifacts/${encodeURIComponent(id)}`, {
    method: "PATCH",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ title }),
  });
  return r.artifact;
}

export async function saveArtifact(id: string, content: string, note = "", baseVersion?: number): Promise<Artifact> {
  const r = await apiJson<{ artifact: Artifact }>(`/api/artifacts/${encodeURIComponent(id)}/content`, {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ content, note, ...(baseVersion ? { base_version: baseVersion } : {}) }),
  });
  return r.artifact;
}

export async function deleteArtifact(id: string): Promise<void> {
  await apiJson(`/api/artifacts/${encodeURIComponent(id)}`, { method: "DELETE" });
}

/** Événement qui demande au chat d'ouvrir un artefact dans son panneau (`detail` : l'identifiant). */
export const OPEN_ARTIFACT_EVENT = "neo:open-artifact";

// --- Dossiers, projets, actions groupées -------------------------------------------------------------------

const J = { "Content-Type": "application/json" };

export async function listFolders(): Promise<ArtifactFolder[]> {
  return (await apiJson<{ folders: ArtifactFolder[] }>("/api/artifact-folders")).folders;
}

export async function createFolder(name: string): Promise<ArtifactFolder> {
  return (await apiJson<{ folder: ArtifactFolder }>("/api/artifact-folders", { method: "POST", headers: J, body: JSON.stringify({ name }) })).folder;
}

export async function renameFolder(id: string, name: string): Promise<ArtifactFolder> {
  return (await apiJson<{ folder: ArtifactFolder }>(`/api/artifact-folders/${encodeURIComponent(id)}`, { method: "PATCH", headers: J, body: JSON.stringify({ name }) })).folder;
}

export const deleteFolder = (id: string) => apiJson(`/api/artifact-folders/${encodeURIComponent(id)}`, { method: "DELETE" });

/** Où ranger : champ absent, inchangé ; `null`, détaché. */
export type Placement = { folder_id?: string | null; project_id?: string | null };

export async function moveArtifact(id: string, place: Placement): Promise<Artifact> {
  return (await apiJson<{ artifact: Artifact }>(`/api/artifacts/${encodeURIComponent(id)}`, { method: "PATCH", headers: J, body: JSON.stringify(place) })).artifact;
}

/** Supprime ou range plusieurs artefacts d'un coup ; `skipped` : hors de portée ou refusés. */
export function bulkArtifacts(ids: string[], action: "delete"): Promise<{ done: number; skipped: number }>;
export function bulkArtifacts(ids: string[], action: "move", place: Placement): Promise<{ done: number; skipped: number }>;
export function bulkArtifacts(ids: string[], action: "delete" | "move", place: Placement = {}) {
  return apiJson<{ done: number; skipped: number }>("/api/artifacts/bulk", { method: "POST", headers: J, body: JSON.stringify({ ids, action, ...place }) });
}
