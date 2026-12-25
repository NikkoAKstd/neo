"use client";

import { tr } from "@/lib/i18n";
import { useRef } from "react";
import { Icon } from "./Icon";

/** Choix d'un fichier : le champ natif parle la langue du navigateur et n'a pas l'allure du reste. */
export function FilePick({ label, accept, file, disabled, onPick }: { label: string; accept?: string; file: File | null; disabled?: boolean; onPick: (f: File | null) => void }) {
  const input = useRef<HTMLInputElement>(null);
  return (
    <div className="file-pick">
      <button type="button" className="btn" disabled={disabled} onClick={() => input.current?.click()}>
        <Icon name="upload" size={15} /> {label}
      </button>
      <span className="muted small ellipsis">{file ? file.name : tr("Aucun fichier choisi")}</span>
      <input
        ref={input}
        type="file"
        hidden
        accept={accept}
        aria-label={label}
        disabled={disabled}
        onChange={(e) => {
          onPick(e.target.files?.[0] ?? null);
          e.target.value = ""; // le même fichier peut être choisi deux fois de suite
        }}
      />
    </div>
  );
}
