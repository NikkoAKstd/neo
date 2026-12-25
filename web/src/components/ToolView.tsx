"use client";

import { decimal } from "@/lib/numbers";
import { tr } from "@/lib/i18n";
import type { Item } from "@/lib/conversation";
import { Icon } from "./Icon";
import { summarize, summaryLine, type ToolItem } from "@/lib/toolgroups";

type Tool = Extract<Item, { kind: "tool" }>;

export function resultText(result: unknown): string {
  if (result == null) return "";
  if (typeof result === "string") return result;
  if (typeof result === "object") {
    const r = result as Record<string, unknown>;
    const parts: string[] = [];
    if (typeof r.output === "string" && r.output) parts.push(r.output);
    if (typeof r.error === "string" && r.error) parts.push(tr("erreur : {0}", r.error));
    if (typeof r.exit_code === "number" && r.exit_code !== 0) parts.push(tr("code de sortie {0}", r.exit_code));
    if (parts.length) return parts.join("\n");
  }
  return JSON.stringify(result, null, 2);
}

export function ToolView({ tool }: { tool: Tool }) {
  const out = resultText(tool.result);
  return (
    <details className={`tool ${tool.status}`}>
      <summary>
        <span className="tool-icon" role="img" aria-label={tool.status === "running" ? tr("en cours") : tool.status === "ok" ? tr("réussi") : tr("échec")}>
          {tool.status === "running" ? <span className="spinner" /> : <Icon name={tool.status === "ok" ? "check" : "alert"} size={14} />}
        </span>
        <span className="tool-name">{tool.name}</span>
        {tool.context && <span className="tool-ctx">{tool.context}</span>}
        {tool.durationS != null && <span className="tool-time">{decimal(tool.durationS)} s</span>}
        <Icon name="chevronRight" size={14} className="tool-chev" />
      </summary>
      {tool.args != null && <pre className="tool-args">{JSON.stringify(tool.args, null, 2)}</pre>}
      {out && <pre className="tool-out">{out.length > 20000 ? tr("{0}\n… (tronqué à l'affichage)", out.slice(0, 20000)) : out}</pre>}
    </details>
  );
}

/**
 * Une suite d'outils d'affilée, repliée en une ligne : le nombre, la durée, les échecs, les outils les plus
 * utilisés ; pendant qu'un outil tourne, son nom prend la place de la liste. Le détail de chacun s'ouvre au clic.
 */
export function ToolGroup({ tools }: { tools: ToolItem[] }) {
  const s = summarize(tools);
  const state = s.running ? "running" : s.failed > 0 ? "error" : "ok";
  return (
    <details className={`tool toolgroup tg-${state}`}>
      <summary>
        <span className="tool-icon" role="img" aria-label={state === "running" ? tr("en cours") : state === "ok" ? tr("réussis") : tr("au moins un échec")}>
          {state === "running" ? <span className="spinner" /> : <Icon name={state === "ok" ? "check" : "alert"} size={14} />}
        </span>
        <span className="tool-name">{summaryLine(s)}</span>
        <span className="tool-ctx">{s.running ? `${s.running.name}${s.running.context ? ` ${s.running.context}` : ""}` : s.names}</span>
        <Icon name="chevronRight" size={14} className="tool-chev" />
      </summary>
      <div className="toolgroup-list">
        {tools.map((t) => (
          <ToolView key={t.id} tool={t} />
        ))}
      </div>
    </details>
  );
}
