"use client";

import { tr } from "@/lib/i18n";
import { useRef, type ReactNode } from "react";
import { deletePath, downloadFile, joinPath, makeDir, nameError, parentPath, renamePath, uploadFile, UPLOAD_MAX_BYTES, writeText, type Entry } from "@/lib/files";
import { errorText } from "@/lib/rpc";
import { useDialogs } from "./Dialogs";

/**
 * Les actions d'un explorateur sur ses fichiers : nouveau dossier, nouveau fichier, envoi, renommage, suppression
 * (un dossier non vide seulement après une seconde confirmation) et téléchargement. Partagé par la page Fichiers et par
 * le volet de la conversation ; le serveur décide de ce qui est permis (racine en lecture seule, liens, quota…).
 */
export function useFileOps(o: {
  dir: string;
  entries: Entry[];
  reload: () => void;
  /** Un chemin disparaît ou change de nom (le fichier ouvert doit suivre). */
  onMoved?: (from: string, to: string | null) => void;
  onCreated?: (path: string) => void;
  say: (text: string, level: "info" | "error") => void;
  /** Avant le premier fichier envoyé (le dossier peut ne pas exister encore). */
  prepare?: () => Promise<unknown>;
}): {
  newFolder: () => void;
  newFile: () => void;
  pickUpload: () => void;
  upload: (files: File[]) => Promise<void>;
  rename: (e: Entry) => void;
  remove: (e: Entry) => void;
  download: (e: Entry) => void;
  hidden: ReactNode;
} {
  const { ask, confirm, dialogs } = useDialogs();
  const input = useRef<HTMLInputElement>(null);
  const fail = (x: unknown) => o.say(errorText(x), "error");
  const taken = (name: string) => o.entries.some((e) => e.name === name);

  const newFolder = () =>
    void ask({
      title: tr("Nouveau dossier"),
      label: tr("Nom du dossier"),
      ok: tr("Créer"),
      check: (v) => nameError(v) || (taken(v.trim()) ? tr("Ce nom existe déjà.") : ""),
    }).then((name) => {
      if (name === null) return;
      makeDir(joinPath(o.dir, name.trim()))
        .then(() => (o.say(tr("Dossier « {0} » créé.", name.trim()), "info"), o.reload()))
        .catch(fail);
    });

  const newFile = () =>
    void ask({
      title: tr("Nouveau fichier"),
      label: tr("Nom du fichier"),
      ok: tr("Créer"),
      check: (v) => nameError(v) || (taken(v.trim()) ? tr("Ce nom existe déjà.") : ""),
    }).then((name) => {
      if (name === null) return;
      const path = joinPath(o.dir, name.trim());
      writeText(path, "")
        .then(() => (o.reload(), o.onCreated?.(path)))
        .catch(fail);
    });

  const upload = async (files: File[]) => {
    let sent = 0;
    await o.prepare?.();
    for (const f of files) {
      if (f.size > UPLOAD_MAX_BYTES) {
        o.say(tr("« {0} » dépasse 10 Mio : il n'est pas envoyé.", f.name), "error");
        continue;
      }
      if (nameError(f.name)) {
        o.say(tr("« {0} » : nom de fichier non permis.", f.name), "error");
        continue;
      }
      if (o.entries.some((e) => e.name === f.name && !e.isDirectory)) {
        const ok = await confirm({ title: tr("Remplacer « {0} » ?", f.name), help: tr("Un fichier de ce nom existe déjà dans ce dossier."), ok: tr("Remplacer"), danger: true });
        if (!ok) continue;
      } else if (taken(f.name)) {
        o.say(tr("« {0} » est un dossier : choisissez un autre nom.", f.name), "error");
        continue;
      }
      try {
        await uploadFile(joinPath(o.dir, f.name), f);
        sent += 1;
      } catch (x) {
        fail(x);
      }
    }
    if (sent > 0) {
      o.say(sent === 1 ? tr("Fichier envoyé.") : tr("{0} fichiers envoyés.", sent), "info");
      o.reload();
    }
  };

  const rename = (e: Entry) =>
    void ask({
      title: tr("Renommer « {0} »", e.name),
      label: tr("Nouveau nom"),
      value: e.name,
      ok: tr("Renommer"),
      check: (v) => nameError(v) || (v.trim() !== e.name && taken(v.trim()) ? tr("Ce nom existe déjà.") : ""),
    }).then((name) => {
      const next = name?.trim();
      if (!next || next === e.name) return;
      const to = joinPath(parentPath(e.path), next);
      renamePath(e.path, to)
        .then(() => (o.onMoved?.(e.path, to), o.reload()))
        .catch(fail);
    });

  const remove = async (e: Entry) => {
    const ok = await confirm({
      title: e.isDirectory ? tr("Supprimer le dossier « {0} » ?", e.name) : tr("Supprimer le fichier « {0} » ?", e.name),
      help: tr("Cette action est définitive : rien n'est mis à la corbeille."),
      ok: tr("Supprimer"),
      danger: true,
    });
    if (!ok) return;
    try {
      try {
        await deletePath(e.path);
      } catch (x) {
        // Un dossier qui a du contenu : seconde confirmation, plus lourde, avant de le vider.
        if (!e.isDirectory || !/not empty/i.test(errorText(x))) throw x;
        const all = await confirm({
          title: tr("« {0} » n'est pas vide", e.name),
          help: tr("Supprimer le dossier ET tout ce qu'il contient ? Les liens sont retirés sans toucher à leur cible. C'est définitif."),
          ok: tr("Tout supprimer"),
          danger: true,
        });
        if (!all) return;
        await deletePath(e.path, true);
      }
      o.onMoved?.(e.path, null);
      o.say(tr("« {0} » supprimé.", e.name), "info");
      o.reload();
    } catch (x) {
      fail(x);
    }
  };

  const download = (e: Entry) => void downloadFile(e.path, e.name).catch(fail);

  const hidden = (
    <>
      <input
        ref={input}
        type="file"
        multiple
        hidden
        onChange={(ev) => {
          const files = Array.from(ev.target.files ?? []);
          ev.target.value = "";
          if (files.length > 0) void upload(files);
        }}
      />
      {dialogs}
    </>
  );
  return { newFolder, newFile, pickUpload: () => input.current?.click(), upload, rename, remove, download, hidden };
}
