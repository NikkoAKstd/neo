"use client";

import { useCallback, useRef, useState } from "react";
import { tr } from "@/lib/i18n";
import { errorText } from "@/lib/rpc";
import { getArtifact, type Artifact } from "@/lib/artifacts";
import { uploadMedia } from "@/lib/files";
import { mediaMaxBytes, saveStudio } from "@/lib/studio";

export type MediaStatus = "idle" | "saving" | "saved" | "error" | "conflict";

/**
 * L'enregistrement d'un média retouché : le nouveau fichier est écrit à côté de l'original (espace de travail de
 * la session), puis l'artefact reçoit une nouvelle version qui pointe dessus. Chaque enregistrement est une
 * version à part : l'original reste (onglet des versions), la version de base suit les réponses du serveur.
 */
export function useMediaSave(art: Pick<Artifact, "id" | "version">, onSaved: (a: Artifact, content: string) => void) {
  const [status, setStatus] = useState<MediaStatus>("idle");
  const [error, setError] = useState("");
  const base = useRef(art.version);
  const busy = useRef(false);
  const refused = useRef<{ path: string; note: string } | null>(null);
  const saved = useRef(onSaved);
  saved.current = onSaved;
  const id = art.id;
  const save = useCallback(
    async (blob: Blob, path: string, note = ""): Promise<boolean> => {
      if (busy.current) return false;
      busy.current = true;
      setStatus("saving");
      setError("");
      try {
        const max = await mediaMaxBytes();
        if (blob.size > max) throw new Error(tr("Le fichier dépasse {0} Mo : réduisez-le (taille ou durée) avant d'enregistrer.", Math.floor(max / 1048576)));
        await uploadMedia(path, blob);
        const r = await saveStudio(id, path, { baseVersion: base.current, note });
        if ("conflict" in r) {
          refused.current = { path, note };
          setError(r.conflict);
          setStatus("conflict");
          return false;
        }
        base.current = r.artifact.version;
        saved.current(r.artifact, path);
        setStatus("saved");
        return true;
      } catch (e) {
        setError(errorText(e));
        setStatus("error");
        return false;
      } finally {
        busy.current = false;
      }
    },
    [id],
  );
  /** Garder ma retouche : le fichier est déjà envoyé, il devient la version suivante de ce que l'autre a écrit. */
  const keepMine = useCallback(async () => {
    const mine = refused.current;
    if (!mine || busy.current) return;
    busy.current = true;
    setStatus("saving");
    try {
      const r = await saveStudio(id, mine.path, { baseVersion: (await getArtifact(id)).artifact.version, note: mine.note });
      if ("conflict" in r) return setStatus("conflict");
      refused.current = null;
      base.current = r.artifact.version;
      setError("");
      saved.current(r.artifact, mine.path);
      setStatus("saved");
    } catch (e) {
      setError(errorText(e));
      setStatus("conflict");
    } finally {
      busy.current = false;
    }
  }, [id]);
  return { status, error, save, keepMine };
}
