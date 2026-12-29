"use client";

import { tr } from "@/lib/i18n";
import { useEffect, useState } from "react";
import { PixelFace } from "../AgentAvatar";
import { saveAvatar, specOf } from "@/lib/agents";
import { HAIR, LABELS, OPTIONS, OUTFIT, PARTS, SKIN, defaultSpec, randomSpec, type AvatarPart, type AvatarSpec } from "@/lib/pixels";
import { errorText } from "@/lib/rpc";

const COLOR_OF: Partial<Record<AvatarPart, Record<string, string>>> = { outfit: OUTFIT, skin: SKIN, hair_color: HAIR };
const FR: Record<string, string> = {
  short: tr("courts"), spiky: tr("en pics"), long: tr("longs"), curly: tr("bouclés"), bun: tr("chignon"), afro: "afro", mohawk: tr("crête"), bob: tr("carré"), buzz: tr("rasés"), none: tr("aucun"),
  smile: tr("sourire"), happy: tr("ravi"), focused: tr("concentré"), calm: tr("calme"), surprised: tr("surpris"), cool: tr("lunettes noires"),
  glasses: tr("lunettes"), headphones: tr("casque"), cap: tr("casquette"), crown: tr("couronne"), antenna: tr("antenne"), mustache: "moustache",
};

/** Éditeur du personnage en pixel art d'un agent : un choix par partie, un aperçu, un tirage au hasard. */
export function AvatarEditor({ name, onClose, onError }: { name: string; onClose: () => void; onError: (m: string) => void }) {
  const [spec, setSpec] = useState<AvatarSpec>(() => defaultSpec(name));
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    let off = false;
    void specOf(name).then((s) => !off && setSpec(s));
    return () => {
      off = true;
    };
  }, [name]);
  const save = (s: AvatarSpec | null) => {
    setBusy(true);
    saveAvatar(name, s)
      .then(onClose)
      .catch((e) => onError(errorText(e)))
      .finally(() => setBusy(false));
  };
  return (
    <div className="avatar-editor">
      <div className="avatar-preview">
        <PixelFace spec={spec} size={112} />
        <div className="row-actions">
          <button type="button" className="btn" disabled={busy} onClick={() => setSpec(randomSpec())}>
            {tr("Au hasard")}
          </button>
        </div>
      </div>
      <div className="avatar-parts">
        {PARTS.map((part) => (
          <div key={part} className="avatar-part">
            <span className="muted small">{LABELS[part]}</span>
            <div className="avatar-choices" role="group" aria-label={LABELS[part]}>
              {(OPTIONS[part] as readonly string[]).map((v) => {
                const color = COLOR_OF[part]?.[v];
                const on = spec[part] === v;
                return color ? (
                  <button key={v} type="button" className={`swatch${on ? " on" : ""}`} style={{ background: color }} aria-label={v} aria-pressed={on} title={v} onClick={() => setSpec({ ...spec, [part]: v })} />
                ) : (
                  <button key={v} type="button" className={`chip-btn${on ? " on" : ""}`} aria-pressed={on} onClick={() => setSpec({ ...spec, [part]: v })}>
                    {FR[v] ?? v}
                  </button>
                );
              })}
            </div>
          </div>
        ))}
        <div className="row-actions">
          <button type="button" className="btn primary" disabled={busy} onClick={() => save(spec)}>
            {tr("Enregistrer")}
          </button>
          <button type="button" className="btn" disabled={busy} onClick={() => save(null)}>
            {tr("Personnage par défaut")}
          </button>
          <button type="button" className="btn ghost" disabled={busy} onClick={onClose}>
            {tr("Annuler")}
          </button>
        </div>
      </div>
    </div>
  );
}
