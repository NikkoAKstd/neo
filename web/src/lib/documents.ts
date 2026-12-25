import { fetchBlob } from "./files";
import { projectCwd, type Project } from "./projects";

/** Le sous-dossier où la fiche d'un projet range ce qu'on y dépose. */
export const DOCUMENTS_DIR = "documents";
/** Ce que l'agent sait chercher (`search_files`, cible `documents`). */
export const isSearchable = (name: string): boolean => /\.(pdf|docx|xlsx|pptx|epub|md|markdown|txt|rst|org|csv)$/i.test(name);
export const isPdf = (path: string): boolean => /\.pdf$/i.test(path);

/** Où sont les fichiers du projet pour `/api/fs/*` ; `null` : son dossier n'est sous aucune racine que Neo peut ouvrir. */
export function projectFiles(p: Project): string | null {
  if (p.isNoProject) return null;
  if (p.workspace) return `/project/${p.id}`;
  const cwd = projectCwd(p);
  return (cwd && p.folder_roots?.[cwd]) || null;
}

/**
 * Le fichier que vise un lien d'une réponse (`docs/bail.pdf#page=12`, `@projets/bail.pdf`), pour `/api/fs/*` ; `null`
 * pour un lien ordinaire. Un chemin relatif part de l'espace de la conversation, jamais au-dessus.
 */
export function fileOfLink(href: string | undefined, storedId: string): { path: string; page?: number } | null {
  if (!href || /^([a-z][a-z0-9+.-]*:|\/|#|\?)/i.test(href)) return null;
  const [raw = "", hash = ""] = href.split("#", 2);
  let path: string;
  try {
    path = decodeURIComponent(raw).replace(/^\.\//, "");
  } catch {
    return null;
  }
  const parts = path.split("/");
  if (parts.includes("..") || path.includes("\0") || !/[^.]\.[a-z0-9]{1,8}$/i.test(parts[parts.length - 1] ?? "")) return null;
  if (!path.startsWith("@")) {
    if (!storedId) return null;
    path = `/workspace/${storedId}/${path}`;
  }
  const page = Number(/^page=(\d{1,6})$/.exec(hash)?.[1]);
  return page > 0 ? { path, page } : { path };
}

/**
 * Ouvre un PDF à sa page dans un nouvel onglet, avec le lecteur du navigateur. L'onglet est ouvert tout de suite (après
 * l'attente du fichier, le navigateur le bloquerait), et le type est imposé : un fichier mal nommé ne devient pas une page.
 */
export async function openPdf(path: string, page?: number): Promise<void> {
  const tab = window.open("", "_blank");
  try {
    const url = URL.createObjectURL(new Blob([await fetchBlob(path)], { type: "application/pdf" }));
    setTimeout(() => URL.revokeObjectURL(url), 10 * 60 * 1000);
    const at = page ? `${url}#page=${page}` : url;
    if (tab) tab.location.href = at;
    else window.location.assign(at);
  } catch (e) {
    tab?.close();
    throw e;
  }
}
