"use client";

import { splitAttachments } from "@/lib/attach";
import { splitDemo } from "@/lib/demo";
import { tr } from "@/lib/i18n";
import { Icon } from "./Icon";

/** La bulle de la personne : son texte, celui de la commande appelée (replié), puis ses pièces jointes en pastilles (jamais les lignes techniques). */
export function UserBubble({ text }: { text: string }) {
  const { body: said, items, command } = splitAttachments(text);
  const { body, demo } = splitDemo(said);
  return (
    <div className="bubble">
      {body}
      {command && (
        <details className="bubble-command">
          <summary>{tr("Texte de /{0}", command.name)}</summary>
          {command.text}
        </details>
      )}
      {demo && (
        <details className="bubble-command">
          <summary>{demo.label}</summary>
          {demo.text}
        </details>
      )}
      {items.length > 0 && (
        <span className="bubble-files">
          {items.map((a, i) => (
            <span key={i} className="bubble-file">
              <Icon name={a.kind === "image" ? "file" : "paperclip"} size={13} />
              {a.name}
            </span>
          ))}
        </span>
      )}
    </div>
  );
}
