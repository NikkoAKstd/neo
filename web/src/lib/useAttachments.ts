"use client";

import { tr } from "@/lib/i18n";
import { useCallback, useEffect, useRef, useState } from "react";
import { apiJson } from "./api";
import { ATTACH_MAX, classify, type Kind, type Ready } from "./attach";
import type { Conversation } from "./conversation";
import { errorText } from "./rpc";

export type Attachment = {
  id: number;
  name: string;
  kind: Kind;
  size: number;
  status: "uploading" | "ready" | "error";
  ref?: string;
  preview?: string;
  error?: string;
};

const dataUrl = (f: File): Promise<string> =>
  new Promise((ok, ko) => {
    const r = new FileReader();
    r.onload = () => ok(String(r.result));
    r.onerror = () => ko(new Error(tr("Lecture du fichier impossible.")));
    r.readAsDataURL(f);
  });

/**
 * Les pièces jointes en cours d'un composer : chacune part au serveur dès l'ajout (image : `/api/chat/image-upload` ;
 * fichier : `file.attach` dans l'espace de travail de la session, ouverte au besoin) et reste « prête » jusqu'à l'envoi.
 */
export function useAttachments(conv: Conversation) {
  const [items, setItems] = useState<Attachment[]>([]);
  const [notice, setNotice] = useState("");
  const next = useRef(1);
  const previews = useRef<string[]>([]);

  useEffect(
    () => () => {
      for (const u of previews.current) URL.revokeObjectURL(u);
    },
    [],
  );

  const patch = (id: number, p: Partial<Attachment>) => setItems((l) => l.map((a) => (a.id === id ? { ...a, ...p } : a)));

  const add = useCallback(
    (files: File[]) => {
      setNotice("");
      let room = ATTACH_MAX - items.length;
      for (const f of files) {
        const v = classify(f);
        if (!v.ok) {
          setNotice(v.reason);
          continue;
        }
        if (room <= 0) {
          setNotice(tr("{0} pièces jointes au plus par message.", ATTACH_MAX));
          break;
        }
        room--;
        const id = next.current++;
        let preview: string | undefined;
        if (v.kind === "image") {
          preview = URL.createObjectURL(f);
          previews.current.push(preview);
        }
        setItems((l) => [...l, { id, name: f.name || (v.kind === "image" ? "image" : "fichier"), kind: v.kind, size: f.size, status: "uploading", preview }]);
        void (async () => {
          try {
            const url = await dataUrl(f);
            if (v.kind === "image") {
              const r = await apiJson<{ path: string; name?: string }>("/api/chat/image-upload", {
                method: "POST",
                headers: { "Content-Type": "application/json" },
                body: JSON.stringify({ filename: f.name || "image", data_url: url }),
              });
              patch(id, { status: "ready", ref: r.path });
            } else {
              await conv.ensure();
              const r = await conv.call<{ ref_text?: string }>("file.attach", { name: f.name, data_url: url });
              if (!r.ref_text) throw new Error(tr("Le serveur n'a pas rendu de référence."));
              patch(id, { status: "ready", ref: r.ref_text });
            }
          } catch (e) {
            patch(id, { status: "error", error: errorText(e) });
          }
        })();
      }
    },
    [items.length, conv],
  );

  const remove = (id: number) => setItems((l) => l.filter((a) => a.id !== id));
  /** Remet des pièces déjà chez le serveur (le message qu'on modifie les portait). */
  const restore = (l: Ready[]) => setItems(l.slice(0, ATTACH_MAX).map((a) => ({ id: next.current++, name: a.name, kind: a.kind, size: 0, status: "ready" as const, ref: a.ref })));
  const clear = () => {
    setItems([]);
    setNotice("");
  };
  const ready: Ready[] = items.filter((a) => a.status === "ready" && a.ref).map((a) => ({ kind: a.kind, name: a.name, ref: a.ref! }));
  const busy = items.some((a) => a.status === "uploading");
  return { items, ready, busy, notice, add, remove, restore, clear };
}
