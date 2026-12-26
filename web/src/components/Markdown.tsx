"use client";

import { copyText } from "@/lib/clipboard";
import { nbsp, tr } from "@/lib/i18n";
import { createContext, useContext, useMemo, useState } from "react";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import { highlight, languageLabel, languageOf } from "@/lib/highlight";
import { Icon } from "./Icon";

export function CodeBlock({ code, lang }: { code: string; lang: string | null }) {
  const [copied, setCopied] = useState(false);
  const html = useMemo(() => highlight(code, lang), [code, lang]);
  const label = languageLabel(lang);
  return (
    <figure className="codeblock">
      <figcaption className="code-head">
        <span className="code-lang">{label ?? "Code"}</span>
        <button
          type="button"
          className="copy"
          aria-label={copied ? tr("Code copié") : tr("Copier le code")}
          onClick={() => {
            void copyText(code.replace(/\n$/, "")).then((ok) => {
              if (!ok) return;
              setCopied(true);
              setTimeout(() => setCopied(false), 1500);
            });
          }}
        >
          <Icon name={copied ? "check" : "copy"} size={14} />
          <span>{copied ? tr("Copié") : tr("Copier")}</span>
        </button>
      </figcaption>
      <pre tabIndex={0}>
        {html !== null ? <code className="hljs" dangerouslySetInnerHTML={{ __html: html }} /> : <code>{code}</code>}
      </pre>
    </figure>
  );
}

/** Dans une conversation : ce que fait un lien vers un de ses fichiers (`fileOfLink`) ; sans `open`, son nom seul. Ailleurs, `null` : un lien ordinaire. */
export const FileLinks = createContext<{ find: (href?: string) => { path: string; page?: number } | null; open?: (f: { path: string; page?: number }) => void } | null>(null);

function MdLink({ href, children }: { href?: string; children?: React.ReactNode }) {
  const files = useContext(FileLinks);
  const file = files?.find(href);
  const show = files?.open;
  if (file && !show) return <span className="file-name">{children}</span>;
  if (file && show) {
    // Son adresse n'existe pas sur le serveur : tout clic (celui du milieu aussi) passe par l'ouverture authentifiée.
    const open = (e: React.MouseEvent) => {
      if (e.button > 1) return;
      e.preventDefault();
      show(file);
    };
    return (
      <a href={href} className="file-link" title={file.path.replace(/^\/workspace\/[^/]+\//, "")} onClick={open} onAuxClick={open}>
        {children}
      </a>
    );
  }
  return (
    <a href={href} target="_blank" rel="noopener noreferrer nofollow">
      {children}
    </a>
  );
}

type MdNode = { type: string; value?: string; children?: MdNode[] };

/** Un « : » ou un « ? » ne passe jamais seul à la ligne ; le code, lui, reste tel quel (ce ne sont pas des nœuds `text`). */
function remarkNbsp() {
  const walk = (n: MdNode) => {
    if (n.type === "text" && n.value) n.value = nbsp(n.value);
    n.children?.forEach(walk);
  };
  return walk;
}

/** Markdown sans HTML brut (react-markdown l'échappe), liens ouverts dans un nouvel onglet. */
export function Markdown({ text }: { text: string }) {
  return (
    <div className="md">
      <ReactMarkdown
        remarkPlugins={[remarkGfm, remarkNbsp]}
        components={{
          a: ({ href, children }) => <MdLink href={href}>{children}</MdLink>,
          table: ({ children }) => (
            <div className="md-table" tabIndex={0} role="region" aria-label={tr("Tableau")}>
              <table>{children}</table>
            </div>
          ),
          pre: ({ children }) => {
            const el = children as React.ReactElement<{ className?: string; children?: React.ReactNode }> | undefined;
            const raw = el?.props?.children;
            const code = Array.isArray(raw) ? raw.join("") : typeof raw === "string" ? raw : "";
            return <CodeBlock code={code} lang={languageOf(el?.props?.className)} />;
          },
        }}
      >
        {text}
      </ReactMarkdown>
    </div>
  );
}
