import { tr } from "@/lib/i18n";
import { isMedia, kindLabel, sizeLabel, type Artifact, type ArtifactVersion, type VersionInfo } from "./artifacts";

type Named = { id: string; name: string };

/**
 * Les lignes du volet « Infos » d'un artefact ouvert, [libellé, valeur]. Pour un média, le contenu n'est que le
 * chemin du fichier : `mediaSize` est le poids du fichier lu, `null` tant qu'il ne l'est pas.
 */
export function artifactInfo(
  art: Artifact,
  ver: ArtifactVersion,
  versions: VersionInfo[],
  mediaSize: number | null,
  places: { folders: Named[]; projects: Named[] },
): [string, string][] {
  const media = isMedia(art.kind);
  const bytes = media ? mediaSize : new Blob([ver.content]).size;
  const total = versions.reduce((n, v) => n + v.size, 0);
  const date = (ms: number) => new Date(ms).toLocaleString();
  const nameIn = (list: Named[], id: string | null) => list.find((x) => x.id === id)?.name;
  const rows: [string, string | undefined][] = [
    [tr("Type"), kindLabel(art.kind) + (art.kind === "code" && art.language ? ` · ${art.language}` : "")],
    [tr("Taille"), bytes === null ? "…" : sizeLabel(bytes)],
    [tr("Fichier"), media ? ver.content : undefined],
    [tr("Versions"), media || versions.length < 2 ? String(versions.length) : tr("{0} · {1} au total", versions.length, sizeLabel(total))],
    [tr("Créé le"), date(art.created_at)],
    [tr("Modifié le"), date(art.updated_at)],
    [tr("Auteur de la version"), ver.author === "user" ? tr("vous") : tr("l'agent")],
    [tr("Note"), ver.note || undefined],
    [tr("Dossier"), nameIn(places.folders, art.folder_id)],
    [tr("Projet"), nameIn(places.projects, art.project_id)],
    [tr("Identifiant"), art.id],
  ];
  return rows.filter((r): r is [string, string] => r[1] !== undefined);
}
