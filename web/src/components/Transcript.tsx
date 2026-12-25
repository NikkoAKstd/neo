"use client";

import { codeNotice } from "@/lib/code";
import { isCronReport } from "@/lib/conversation";
import { fileOfLink } from "@/lib/documents";
import type { SharedMessage } from "@/lib/shares";
import { FileLinks, Markdown } from "./Markdown";
import { UserBubble } from "./UserBubble";

/** Un fichier de la conversation n'est pas dans la copie : son nom reste, sans lien. */
const NAMES = { find: (href?: string) => fileOfLink(href, "-") };

/** La copie d'une conversation, à lire : ni serveur, ni fichiers. */
export function Transcript({ messages }: { messages: SharedMessage[] }) {
  return (
    <FileLinks.Provider value={NAMES}>
      {messages.map((m, i) =>
        m.role === "assistant" || isCronReport(m.text) ? (
          <div key={i} className="msg assistant"><Markdown text={m.text} /></div>
        ) : codeNotice(m.text) ? (
          <p key={i} className="muted small">{codeNotice(m.text)}</p>
        ) : (
          <div key={i} className="msg user"><UserBubble text={m.text} /></div>
        ),
      )}
    </FileLinks.Provider>
  );
}
