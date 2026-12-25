import { tr } from "@/lib/i18n";
// Fichiers et Git des dossiers de l'hôte déclarés dans `tools.roots` (jamais de chemin réel :
// `@racine/chemin/relatif`). crates/server/src/rest/{fs,git}.rs.

import { apiFetch, apiJson } from "./api";

export type Root = { name: string; mode: string; virtual: string };
export type Entry = { name: string; path: string; isDirectory: boolean };
export type GitFile = { path: string; staged: boolean; unstaged: boolean; untracked: boolean; conflicted: boolean };
export type GitStatus = {
  branch: string | null;
  defaultBranch: string | null;
  detached: boolean;
  ahead: number;
  behind: number;
  changed: number;
  added: number;
  removed: number;
  files: GitFile[];
} | null;

const j = { "Content-Type": "application/json" };
const qs = (o: Record<string, string>) => new URLSearchParams(o).toString();

export const listRoots = async () => (await apiJson<{ roots: Root[] }>("/api/fs/roots")).roots;

export async function listDir(path: string): Promise<{ entries: Entry[]; error?: string }> {
  return apiJson(`/api/fs/list?${qs({ path })}`);
}
/** `/api/fs/read-text` répond `{text, binary, truncated, …}` (le contenu est dans `text`, pas `content`). */
export type ReadText = { text?: string; content?: string; binary?: boolean; truncated?: boolean };

/** Un fichier qui n'est pas du texte : rien à afficher, il se télécharge. */
export class BinaryFile extends Error {
  constructor() {
    super(tr("Ce fichier n'est pas du texte : téléchargez-le pour l'ouvrir."));
  }
}

/** Écrit `text` si le fichier est encore tel qu'on l'a lu (`seen`) ; sinon rend `false` sans rien écrire (l'agent ou quelqu'un l'a changé). */
export async function writeIfSame(read: () => Promise<string>, seen: string, write: () => Promise<unknown>): Promise<boolean> {
  if ((await read()) !== seen) return false;
  await write();
  return true;
}

/** Le texte d'un fichier et si seul son début a été lu (aperçu limité) ; un binaire n'a pas d'aperçu (erreur claire). */
export async function readTextInfo(path: string): Promise<{ text: string; truncated: boolean }> {
  const r = await apiJson<ReadText>(`/api/fs/read-text?${qs({ path })}`).catch((e: unknown) => {
    // Le refus d'un binaire est écrit pour l'agent (« use shell_exec with file/xxd… ») : ici, on le dit autrement.
    throw e instanceof Error && /shell_exec|binary|could not be read/i.test(e.message) ? new BinaryFile() : e;
  });
  if (r.binary) throw new BinaryFile();
  const text = r.text ?? r.content;
  return { text: typeof text === "string" ? text : "", truncated: !!r.truncated };
}

export const writeText = (path: string, content: string) =>
  apiJson("/api/fs/write-text", { method: "POST", headers: j, body: JSON.stringify({ path, content }) });

/** Supprime un fichier ou un dossier. `recursive` : le dossier avec son contenu (sinon le serveur refuse un dossier non vide). */
export const deletePath = (path: string, recursive = false) =>
  apiJson("/api/fs/delete", { method: "POST", headers: j, body: JSON.stringify({ path, recursive }) });
export const makeDir = (path: string) => apiJson("/api/fs/mkdir", { method: "POST", headers: j, body: JSON.stringify({ path }) });
/** Renomme ou déplace (dans la même racine) ; ne remplace jamais une entrée existante. */
export const renamePath = (from: string, to: string) =>
  apiJson("/api/fs/rename", { method: "POST", headers: j, body: JSON.stringify({ from, to }) });
/** Plus gros fichier envoyé ou téléchargé (le serveur refuse au-delà : 10 Mio à l'envoi). */
export const UPLOAD_MAX_BYTES = 10 * 1024 * 1024;
/** Envoie un fichier (octets bruts) à `path`, qu'il remplace s'il existe. */
/** Un média du Studio (image retouchée, extrait vidéo) : envoyé en flux, jusqu'à `media.studio.max_mb` (200 Mo par défaut). */
export const uploadMedia = (path: string, file: Blob) =>
  apiJson(`/api/fs/upload-media?${qs({ path })}`, { method: "POST", headers: { "content-type": "application/octet-stream" }, body: file });

export const uploadFile = (path: string, file: Blob) =>
  apiJson(`/api/fs/upload?${qs({ path })}`, { method: "POST", headers: { "content-type": "application/octet-stream" }, body: file });
/** Télécharge un fichier : récupéré avec le jeton, puis enregistré par le navigateur sous `name`. */
export async function downloadFile(path: string, name: string): Promise<void> {
  const res = await apiFetch(`/api/fs/download?${qs({ path })}`);
  if (!res.ok) throw new Error(tr("Téléchargement impossible (HTTP {0}).", res.status));
  const url = URL.createObjectURL(await res.blob());
  const a = document.createElement("a");
  a.href = url;
  a.download = name;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

/** Une vidéo (mp4, webm, mov) d'après le nom : elle s'affiche dans un lecteur, pas comme du texte. */
export const isVideoName = (name: string): boolean => /\.(mp4|webm|mov)$/i.test(name);

/** Un document dont le serveur ne rend que le texte extrait : il se lit ici, mais l'enregistrer remplacerait le document. */
export const isDocumentName = (name: string): boolean => /\.(pdf|docx?|xlsx?|pptx?|epub|odt|ods|odp|rtf)$/i.test(name);

/** Une image d'après le nom : elle s'affiche. */
export const isImageName = (name: string): boolean => /\.(png|jpe?g|gif|webp|avif|bmp|ico|svg)$/i.test(name);

/** Récupère un fichier avec le jeton et rend une URL locale (`blob:`) à libérer par `URL.revokeObjectURL`. */
export async function fetchObjectUrl(path: string, onSize?: (bytes: number) => void): Promise<string> {
  const blob = await fetchBlob(path);
  onSize?.(blob.size);
  return URL.createObjectURL(blob);
}

/** Récupère un fichier avec le jeton (octets en mémoire). */
export async function fetchBlob(path: string): Promise<Blob> {
  const res = await apiFetch(`/api/fs/download?${qs({ path })}`);
  if (!res.ok) throw new Error(tr("Téléchargement impossible (HTTP {0}).", res.status));
  return res.blob();
}

export const joinPath = (dir: string, name: string): string => `${dir.replace(/\/+$/, "")}/${name}`;

/** Un nom d'entrée valable ? Rend le message d'erreur, ou "" si le nom convient. */
export function nameError(name: string): string {
  const n = name.trim();
  if (!n) return tr("Le nom est vide.");
  if (n === "." || n === "..") return tr("Ce nom n'est pas permis.");
  if (/[\\/\0]/.test(n)) return tr("Un nom ne peut pas contenir « / ».");
  if (n.length > 200) return tr("Nom trop long.");
  return "";
}

export const gitStatus = (path: string) => apiJson<GitStatus>(`/api/git/status?${qs({ path })}`);
export const gitDiff = async (path: string, file: string) =>
  (await apiJson<{ diff: string }>(`/api/git/file-diff?${qs({ path, file })}`)).diff;
export const gitStage = (path: string, file?: string) =>
  apiJson("/api/git/review/stage", { method: "POST", headers: j, body: JSON.stringify({ path, ...(file ? { file } : {}) }) });
export const gitUnstage = (path: string, file?: string) =>
  apiJson("/api/git/review/unstage", { method: "POST", headers: j, body: JSON.stringify({ path, ...(file ? { file } : {}) }) });
export const gitCommit = (path: string, message: string) =>
  apiJson("/api/git/review/commit", { method: "POST", headers: j, body: JSON.stringify({ path, message }) });

export type GitBranch = { name: string; checkedOut?: boolean; isDefault: boolean; isRemote: boolean; worktreePath?: string | null };
export const gitBranches = async (path: string) => (await apiJson<{ branches: GitBranch[] }>(`/api/git/branches?${qs({ path })}`)).branches;
export const gitBaseBranches = async (path: string) => (await apiJson<{ branches: Array<{ name: string; isRemote: boolean; isDefault: boolean }> }>(`/api/git/base-branches?${qs({ path })}`)).branches;
export type GitWorktree = { path: string; branch: string | null; isMain: boolean; detached: boolean; locked: boolean };
export const gitWorktrees = async (path: string) => (await apiJson<{ worktrees: GitWorktree[] }>(`/api/git/worktrees?${qs({ path })}`)).worktrees;
export const gitSwitchBranch = (path: string, branch: string) => apiJson<{ branch: string }>("/api/git/branch/switch", { method: "POST", headers: j, body: JSON.stringify({ path, branch }) });
/** Remet UN fichier dans l'état de HEAD (l'arbre entier n'est jamais remis à zéro) : les modifications sont perdues. */
export const gitRevert = (path: string, file: string) => apiJson("/api/git/review/revert", { method: "POST", headers: j, body: JSON.stringify({ path, file }) });
export type GitReviewFile = { path: string; added: number; removed: number; status: string; staged: boolean };
/** Les fichiers d'une revue : `uncommitted` (arbre de travail) ou `branch` (tout ce que la branche ajoute à `base`). */
export const gitReview = (path: string, scope: "uncommitted" | "branch", base?: string) =>
  apiJson<{ files: GitReviewFile[]; base: string | null }>(`/api/git/review/list?${qs({ path, scope, ...(base ? { base } : {}) })}`);
export const gitReviewDiff = async (path: string, file: string, scope: "uncommitted" | "branch", base?: string) =>
  (await apiJson<{ diff: string }>(`/api/git/review/diff?${qs({ path, file, scope, ...(base ? { base } : {}) })}`)).diff;
export const gitRoot = async (path: string) => (await apiJson<{ root: string | null }>(`/api/fs/git-root?${qs({ path })}`)).root;
export const gitCommitContext = (path: string) => apiJson<{ diff: string; recent: string }>(`/api/git/review/commit-context?${qs({ path })}`);

export const parentPath = (p: string): string => {
  const i = p.lastIndexOf("/");
  return i <= 0 ? p : p.slice(0, i);
};
