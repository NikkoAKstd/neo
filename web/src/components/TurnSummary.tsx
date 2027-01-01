"use client";

import { tr } from "@/lib/i18n";
import { useState } from "react";
import { gitDiff } from "@/lib/files";
import { errorText } from "@/lib/rpc";
import { changesLine, countDiff } from "@/lib/turnchanges";
import type { TurnChanges } from "@/lib/useTurnChanges";
import { diffNumbers } from "@/lib/diffNumbers";
import { diffColors } from "@/lib/diffColors";
import { Icon } from "./Icon";

export function DiffBlock({ text, label, className }: { text: string; label?: string; className?: string }) {
  const lines = text.split("\n");
  const numbers = diffNumbers(lines);
  const colours = diffColors(lines);
  return (
    <pre className={className ? `diff ${className}` : "diff"} aria-label={label} tabIndex={0}>
      {lines.map((l, i) => (
        <div key={i} data-n={numbers?.[i]} className={l.startsWith("+") && !l.startsWith("+++") ? "add" : l.startsWith("-") && !l.startsWith("---") ? "del" : ""}>
          {colours[i] == null ? (
            l || " "
          ) : (
            <>
              {l[0]}
              {/* highlight.js escapes what it is given: the file is shown, never interpreted. */}
              <span dangerouslySetInnerHTML={{ __html: colours[i]! }} />
            </>
          )}
        </div>
      ))}
    </pre>
  );
}

/**
 * Sous la dernière réponse : « 4 fichiers modifiés · +62 −18 ». Un clic déroule les fichiers ; chacun montre son diff.
 * « Retirer ce tour » enlève les messages du tour de la conversation (les fichiers, eux, ne sont pas restaurés).
 */
export function TurnSummary({ changes, disabled, onUndo, onOpenFiles, onReview }: { changes: TurnChanges; disabled?: boolean; onUndo: () => Promise<void> | void; onOpenFiles: () => void; onReview?: () => void }) {
  const [open, setOpen] = useState(false);
  const [diffs, setDiffs] = useState<Record<string, string | "loading" | "error">>({});
  const [err, setErr] = useState("");
  const [confirm, setConfirm] = useState(false);

  const load = (file: string) => {
    if (diffs[file] && diffs[file] !== "error") return;
    setDiffs((d) => ({ ...d, [file]: "loading" }));
    gitDiff(changes.path, file)
      .then((t) => setDiffs((d) => ({ ...d, [file]: t })))
      .catch((e) => {
        setErr(errorText(e));
        setDiffs((d) => ({ ...d, [file]: "error" }));
      });
  };

  return (
    <details className="tsum" open={open} onToggle={(e) => setOpen((e.currentTarget as HTMLDetailsElement).open)}>
      <summary>
        <Icon name="git" size={15} />
        <span className="tsum-line">{changesLine(changes)}</span>
        <Icon name="chevronRight" size={14} className="tool-chev" />
      </summary>
      <ul className="tsum-files">
        {changes.files.slice(0, 20).map((f) => {
          const d = diffs[f];
          const stat = typeof d === "string" && d !== "loading" && d !== "error" ? countDiff(d) : null;
          return (
            <li key={f}>
              {changes.git ? (
                <button type="button" className="tsum-file" aria-expanded={!!d && d !== "error"} onClick={() => (d && d !== "error" && d !== "loading" ? setDiffs((x) => { const n = { ...x }; delete n[f]; return n; }) : load(f))}>
                  <code>{f}</code>
                  {stat && <span className="muted small">+{stat.added} −{stat.removed}</span>}
                  {d === "loading" && <span className="spinner" aria-hidden="true" />}
                </button>
              ) : (
                <span className="tsum-file static">
                  <code>{f}</code>
                </span>
              )}
              {typeof d === "string" && d !== "loading" && d !== "error" && <DiffBlock text={d || tr("(aucun changement lisible)")} />}
            </li>
          );
        })}
        {changes.files.length > 20 && <li className="muted small">{tr("… et")}{" "}{changes.files.length - 20}{" "}{tr("autres.")}</li>}
      </ul>
      {err && <div className="error small pad">{err}</div>}
      <div className="tsum-actions">
        <button type="button" className="btn ghost" onClick={onOpenFiles}>
          <Icon name="folderOpen" size={14} />{" "}{tr("Voir les fichiers")}
        </button>
        {onReview && (
          <button type="button" className="btn ghost" onClick={onReview} title={tr("Revoir le diff de chaque fichier écrit par l'agent et rétablir celui que vous ne voulez pas")}>
            <Icon name="git" size={14} />{" "}{tr("Revoir et rétablir")}
          </button>
        )}
        {confirm ? (
          <span className="tsum-confirm">
            {tr("Retirer ce tour de la conversation ? Les fichiers ne sont pas restaurés.")}
            <button type="button" className="btn danger" disabled={disabled} onClick={() => void Promise.resolve(onUndo()).finally(() => setConfirm(false))}>
              {tr("Retirer")}
            </button>
            <button type="button" className="btn ghost" onClick={() => setConfirm(false)}>
              {tr("Garder")}
            </button>
          </span>
        ) : (
          <button type="button" className="btn ghost" disabled={disabled} onClick={() => setConfirm(true)}>
            <Icon name="refresh" size={14} />{" "}{tr("Retirer ce tour")}
          </button>
        )}
      </div>
    </details>
  );
}
