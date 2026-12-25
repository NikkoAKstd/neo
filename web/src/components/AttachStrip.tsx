"use client";

import { tr } from "@/lib/i18n";
import type { Attachment } from "@/lib/useAttachments";
import { fmtBytes } from "@/lib/attach";
import { Icon } from "./Icon";
import { Info } from "./Info";

/** Les pièces jointes du message en préparation : vignette ou icône, nom, taille, état, retrait. */
export function AttachStrip({ items, notice, visionHint, onRemove }: { items: Attachment[]; notice: string; visionHint: boolean; onRemove: (id: number) => void }) {
  if (items.length === 0 && !notice) return null;
  return (
    <div className="astrip">
      {items.length > 0 && (
        <ul className="astrip-list" aria-label={tr("Pièces jointes")}>
          {items.map((a) => (
            <li key={a.id} className={`achip ${a.status}`}>
              {a.preview ? (
                // eslint-disable-next-line @next/next/no-img-element
                <img src={a.preview} alt="" className="achip-thumb" />
              ) : (
                <span className="achip-icon">
                  <Icon name="file" size={16} />
                </span>
              )}
              <span className="achip-text">
                <span className="achip-name" title={a.name}>{a.name}</span>
                <span className="achip-meta">
                  {a.status === "uploading" ? tr("Envoi…") : a.status === "error" ? a.error ?? tr("Échec de l'envoi") : a.size > 0 ? fmtBytes(a.size) : tr("Déjà envoyée")}
                </span>
              </span>
              {a.status === "uploading" && <span className="spinner" aria-hidden="true" />}
              <button type="button" className="icon-btn" aria-label={tr("Retirer {0}", a.name)} onClick={() => onRemove(a.id)}>
                <Icon name="close" size={14} />
              </button>
            </li>
          ))}
        </ul>
      )}
      {visionHint && items.some((a) => a.kind === "image") && (
        <p className="astrip-note">{tr("Images lues par un autre modèle")} <Info about={tr("Images lues par un autre modèle")}>{tr("Ce modèle ne lit pas les images lui-même : elles passent par l'outil vision_analyze, qui demande un modèle de vision réglé sur le serveur.")}</Info></p>
      )}
      {notice && (
        <p className="astrip-note warn" role="status">
          {notice}
        </p>
      )}
    </div>
  );
}
