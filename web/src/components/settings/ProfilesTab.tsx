"use client";

import { askConfirm } from "../Dialogs";
import { agentName } from "@/lib/agentName";
import { tr, trn } from "@/lib/i18n";
import { Menu } from "../Menu";
import Link from "next/link";
import { Fragment, useState } from "react";
import { Err, useLoad } from "./common";
import { createProfile, deleteProfile, mcpTools, profiles, type McpToolCatalog } from "@/lib/settings";
import { errorText } from "@/lib/rpc";
import { agentSlug } from "@/lib/projects";
import { AgentAvatar } from "../AgentAvatar";
import { ApiKeys } from "./ApiKeys";
import { ApprovalRules } from "./ApprovalRules";
import { AvatarEditor } from "./AvatarEditor";
import { ChatAccounts } from "./ChatAccounts";
import { Info } from "../Info";

/** « 2 serveurs MCP · 7 outils » : ce que l'agent peut utiliser (outils activés, dans la limite que l'administrateur lui laisse). Vide sans serveur MCP. */
export function mcpSummary(cat: McpToolCatalog | null, agent: string): string {
  const ceiling = cat?.agents.find((a) => a.name === agent)?.tools ?? null;
  const allows = (server: string, tool: string) => !ceiling || ceiling.some((p) => p === "*" || p === `${server}/*` || p === `${server}/${tool}`);
  let servers = 0;
  let tools = 0;
  for (const s of cat?.servers ?? []) {
    const on = s.tools.filter((t) => t.enabled && allows(s.name, t.name));
    // Un serveur jamais testé n'a pas d'outils connus : on le compte s'il n'est pas écarté.
    if (s.tools.length ? on.length : !ceiling || ceiling.some((p) => p === "*" || p.startsWith(`${s.name}/`))) servers++;
    tools += on.length;
  }
  if (!servers) return "";
  return `${trn(servers, "{0} serveur MCP", "{0} serveurs MCP")}${tools ? ` · ${trn(tools, "{0} outil", "{0} outils")}` : ""}`;
}

export function ProfilesTab() {
  const list = useLoad(profiles);
  const cat = useLoad(mcpTools);
  const [name, setName] = useState("");
  const [err, setErr] = useState("");
  const [editing, setEditing] = useState("");
  const slug = agentSlug(name);
  const mcp = (agent: string) => mcpSummary(cat.data, agent);
  return (
    <div className="stack-lg">
      <Err text={err || list.err} />
      <section className="panel form">
        <div className="card-title">{tr("Agents")} <Info about={tr("Agents")}>{tr("Un agent a son modèle, ses skills, son âme et ses permissions ; il peut siéger dans un salon.")}{" "}{tr("Les serveurs MCP et les outils d'un agent se choisissent dans son éditeur.")}</Info></div>
        <ul className="rows">
          {(list.data ?? []).map((p) => (
            <Fragment key={p.name}>
            <li>
              <button type="button" data-tour="avatar" className="avatar-btn" title={tr("Changer le personnage de {0}", agentName(p.name, p.display_name))} aria-label={tr("Changer le personnage de {0}", agentName(p.name, p.display_name))} onClick={() => setEditing(editing === p.name ? "" : p.name)}>
                <AgentAvatar name={p.name} size={44} />
              </button>
              <div className="row-main static">
                <span>
                  <b>{agentName(p.name, p.display_name)}</b> {p.is_default && <span className="pill">{tr("par défaut")}</span>}
                </span>
                <span className="muted small">
                  {p.model ?? "—"} · {tr("{0} skill(s)", p.skill_count ?? 0)}{mcp(p.name) ? ` · ${mcp(p.name)}` : ""}
                </span>
                {p.description && <span className="muted small clamp">{p.description}</span>}
              </div>
              <div className="row-ctl">
              <Link className="btn" href={`/agents/?name=${encodeURIComponent(p.name)}`}>
                {tr("Éditeur")}
              </Link>
              <Link className="btn ghost" href={`/memory/?tab=soul&profile=${encodeURIComponent(p.name)}`}>
                {tr("Définition")}
              </Link>
              {!p.is_default && (
                <Menu
                  label={tr("Actions de l'agent {0}", agentName(p.name, p.display_name))}
                  items={[
                    {
                      label: tr("Supprimer l'agent"),
                      icon: "trash",
                      danger: true,
                      onSelect: () =>
                        void askConfirm({ title: tr("Supprimer l'agent « {0} » ?", agentName(p.name, p.display_name)), help: tr("Toutes ses conversations, sa mémoire et ses réglages sont effacés avec lui, définitivement."), ok: tr("Supprimer l'agent"), danger: true }).then(
                          (ok) => void (ok && deleteProfile(p.name).then(list.reload).catch((e) => setErr(errorText(e)))),
                        ),
                    },
                  ]}
                />
              )}
              </div>
            </li>
            {editing === p.name && (
              <li className="avatar-li">
                <AvatarEditor name={p.name} onClose={() => setEditing("")} onError={setErr} />
              </li>
            )}
            </Fragment>
          ))}
        </ul>
        <form
          className="composer inline"
          onSubmit={(e) => {
            e.preventDefault();
            createProfile(slug)
              .then(() => {
                setName("");
                setErr("");
                list.reload();
              })
              .catch((x) => setErr(errorText(x)));
          }}
        >
          <input className="input" value={name} placeholder={tr("Nom du nouvel agent")} title={tr("Minuscules, chiffres et tirets")} aria-label={tr("Nom du nouvel agent (minuscules, chiffres, tirets)")} onChange={(e) => setName(e.target.value)} />
          <button className="btn primary" disabled={!slug}>
            {tr("Créer")}
          </button>
        </form>
        {slug && slug !== name.trim() && <p className="muted small" role="status">{tr("Il s'appellera « {0} » : minuscules, chiffres et tirets.", slug)}</p>}
      </section>
      <ApprovalRules />
      <ChatAccounts />
      <ApiKeys agents={list.data ?? []} />
    </div>
  );
}
