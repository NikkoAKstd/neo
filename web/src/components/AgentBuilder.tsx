"use client";

import { agentName } from "@/lib/agentName";
import { toolsetLabel } from "@/lib/serverText";
import { askConfirm } from "./Dialogs";
import { tr } from "@/lib/i18n";
import { Icon, type IconName } from "./Icon";
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { exportAgent,
  buildSubagent, changed, deleteSubagent, saveMcp, saveSkills, saveHttpTools, emptyHttpTool, type HttpTool, emptySub, lineDiff, loadOffsets, saveOffsets, clampOffset, type Offsets, loadBuilder, parseSubagent, saveMeta, savePolicy, saveSubagent, saveTests, validateSubagent,
  type Builder, type DiffLine, type Policy, type SubForm,
} from "@/lib/agentBuilder";
import { writeSoul } from "@/lib/memory";
import { mayLeave, useUnsaved } from "@/lib/useUnsaved";
import { errorText } from "@/lib/rpc";
import { profiles, type Profile } from "@/lib/settings";
import { ConversationScope, useConv, useConvState, useSharedConversation } from "@/lib/useConversation";
import type { Item } from "@/lib/conversation";
import { AgentAvatar } from "./AgentAvatar";
import { Err } from "./settings/common";
import { ApprovalView } from "./Cards";
import { Markdown } from "./Markdown";
import { ToolView } from "./ToolView";
import { DiffBlock } from "./TurnSummary";
import { fenced } from "@/lib/fence";
import { HttpError } from "@/lib/api";
import { testTemplate } from "@/lib/testTemplate";
import { Info } from "./Info";
import { AgentFilePreview } from "./AgentFilePreview";

/** Les nœuds du canevas : l'agent au centre, ses réglages à gauche, ses sous-agents à droite. */
type Sel = "agent" | "model" | "rights" | "tools" | "skills" | "mcp" | "http" | "memory" | `sub:${string}`;
const NEW = "sub:+";

/** The changed lines and one line around each, drawn like every other diff. */
function DiffView({ lines }: { lines: DiffLine[] }) {
  const text = lines
    .filter((l, i) => l.t !== " " || lines.slice(Math.max(0, i - 1), i + 2).some((n) => n.t !== " "))
    .map((l) => `${l.t} ${l.s}`)
    .join("\n");
  return <DiffBlock text={text} label={tr("Changements")} />;
}

export function AgentBuilder() {
  const st = useConvState();
  const [list, setList] = useState<Profile[]>([]);
  const [name, setName] = useState("");
  const [b, setB] = useState<Builder | null>(null);
  const [sel, setSel] = useState<Sel>("agent");
  const [mode, setMode] = useState<"canvas" | "source" | "test">("canvas");
  const [err, setErr] = useState("");
  const [note, setNote] = useState("");

  useEffect(() => {
    const p = new URLSearchParams(window.location.search).get("name");
    if (p) setName(p);
  }, []);
  useEffect(() => {
    if (st.conn !== "open") return;
    profiles().then((l) => {
      setList(l);
      setName((n) => n || l[0]?.name || "default");
    }).catch((e) => setErr(errorText(e)));
  }, [st.conn]);
  const reload = useCallback(() => {
    if (!name || st.conn !== "open") return;
    loadBuilder(name).then((d) => { setB(d); setErr(""); }).catch((e) => setErr(errorText(e)));
  }, [name, st.conn]);
  useEffect(() => { setB(null); setSel("agent"); reload(); }, [reload]);

  // Une saisie dans l'un des formulaires : la quitter (autre boîte, autre agent, autre onglet) se demande.
  const [dirty, setDirty] = useState(false);
  useUnsaved(dirty);
  const leave = (go: () => void) => void mayLeave().then((yes) => { if (yes) { setDirty(false); go(); } });
  const ok = (msg: string) => { setNote(msg); setErr(""); setDirty(false); reload(); };
  const fail = (e: unknown) => {
    const changedMeanwhile = e instanceof HttpError && e.status === 409;
    setErr(changedMeanwhile ? tr("Quelqu'un a modifié cet agent entre-temps : rechargez la page pour voir sa version avant d'enregistrer.") : errorText(e));
    setNote("");
  };

  return (
    <div className="ab">
      <header className="ab-bar">
        <h1 className="page-title">{tr("Éditeur d'agent")}</h1>
        <select className="input" aria-label={tr("Agent")} value={name} onChange={(e) => { const to = e.target.value; leave(() => setName(to)); }}>
          {list.map((p) => <option key={p.name} value={p.name}>{agentName(p.name, p.display_name)}</option>)}
        </select>
        <div className="seg" role="tablist">
          {(["canvas", "source", "test"] as const).map((m) => (
            <button key={m} role="tab" aria-selected={mode === m} className={mode === m ? "on" : ""} onClick={() => m !== mode && leave(() => setMode(m))}>
              {m === "canvas" ? tr("Canevas") : m === "source" ? tr("Source") : tr("Test")}
            </button>
          ))}
        </div>
        <button type="button" className="btn" disabled={!b} title={tr("Une archive de l'agent, sans sa mémoire, ses conversations ni ses secrets")} onClick={() => void exportAgent(name).then(() => setErr(""), fail)}>
          <Icon name="download" size={14} /> {tr("Exporter")}
        </button>
        <AgentFilePreview onCreated={(created, left) => leave(() => {
          setNote(left.length ? tr("Agent « {0} » créé. Non repris : {1}", created, left.join(", ")) : tr("Agent « {0} » créé", created));
          setErr("");
          profiles().then((l) => { setList(l); setName(created); }).catch(fail);
        })} />
      </header>
      <Err text={err} />
      {note && <p className="muted small" role="status">{note}</p>}
      {b && mode !== "test" && (
        // `data-free` : un champ qui ne s'enregistre pas (filtre). Un sélecteur de fichier de l'onglet Source passe par `leave`.
        <div className="ab-forms" onChange={(e) => { if (!(e.target as HTMLElement).closest("[data-free]")) setDirty(true); }}>
          {mode === "canvas"
            ? <Canvas b={b} sel={sel} setSel={(s) => (s === sel ? undefined : leave(() => setSel(s)))} onDone={ok} onFail={fail} />
            : <Source b={b} onDone={ok} onFail={fail} leave={leave} />}
        </div>
      )}
      {b && mode === "test" && <TestPanel key={b.name} b={b} />}
    </div>
  );
}

type Common = { b: Builder; onDone: (m: string) => void; onFail: (e: unknown) => void };

function Canvas({ b, sel, setSel, onDone, onFail }: Common & { sel: Sel; setSel: (s: Sel) => void }) {
  const box = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState<Offsets>({});
  const [wide, setWide] = useState(false);
  const justDragged = useRef(false);
  useEffect(() => { setPos(loadOffsets(b.name)); }, [b.name]);
  const [edges, setEdges] = useState<Array<[number, number, number, number]>>([]);
  const subs = b.subagents.map((s) => `sub:${s.name}` as Sel);
  const ids: Sel[] = ["agent", "model", "rights", "tools", "memory", "skills", "mcp", "http", ...subs, NEW as Sel];
  useLayoutEffect(() => {
    const draw = () => {
      const c = box.current;
      if (!c) return;
      const at = (id: string) => c.querySelector<HTMLElement>(`[data-node="${CSS.escape(id)}"]`);
      const hub = at("agent");
      setWide(c.clientWidth >= 520);
      if (!hub || c.clientWidth < 520) return setEdges([]);
      const hr = hub.getBoundingClientRect();
      const o = c.getBoundingClientRect();
      const out: Array<[number, number, number, number]> = [];
      for (const id of ids) {
        const el = id === "agent" ? null : at(id);
        if (!el) continue;
        const r = el.getBoundingClientRect();
        const left = r.left < hr.left;
        out.push([
          (left ? r.right : r.left) - o.left, r.top + r.height / 2 - o.top,
          (left ? hr.left : hr.right) - o.left, hr.top + hr.height / 2 - o.top,
        ]);
      }
      setEdges(out);
    };
    draw();
    const ro = new ResizeObserver(draw);
    if (box.current) ro.observe(box.current);
    return () => ro.disconnect();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [b, sel, pos]);
  const move = (id: string, el: HTMLElement, x: number, y: number) => {
    const c = box.current;
    if (!c) return;
    const cur = pos[id] ?? { x: 0, y: 0 };
    const r = el.getBoundingClientRect();
    const o = c.getBoundingClientRect();
    const next = {
      x: Math.round(clampOffset(x, r.left - cur.x, r.width, o.left, o.right)),
      y: Math.round(clampOffset(y, r.top - cur.y, r.height, o.top, o.bottom)),
    };
    setPos((p) => ({ ...p, [id]: next }));
    return next;
  };
  const persist = (p: Offsets) => saveOffsets(b.name, p);
  /** Déplacement d'une boîte : glisser (sans bloquer le clic simple) ou Alt + flèches au clavier. */
  const drag = (id: string) => ({
    style: wide && pos[id] ? { transform: `translate(${pos[id].x}px, ${pos[id].y}px)` } : undefined,
    onPointerDown: (e: React.PointerEvent<HTMLElement>) => {
      if (!wide || e.button !== 0) return;
      const el = e.currentTarget;
      const sx = e.clientX, sy = e.clientY;
      const base = pos[id] ?? { x: 0, y: 0 };
      let moved = false;
      let last: Offsets = pos;
      const onMove = (ev: PointerEvent) => {
        const dx = ev.clientX - sx, dy = ev.clientY - sy;
        if (!moved && Math.hypot(dx, dy) < 5) return;
        moved = true;
        const n = move(id, el, base.x + dx, base.y + dy);
        if (n) last = { ...last, [id]: n };
      };
      const onUp = () => {
        window.removeEventListener("pointermove", onMove);
        window.removeEventListener("pointerup", onUp);
        window.removeEventListener("pointercancel", onUp);
        if (moved) { justDragged.current = true; setTimeout(() => { justDragged.current = false; }, 0); persist(last); }
      };
      window.addEventListener("pointermove", onMove);
      window.addEventListener("pointerup", onUp);
      window.addEventListener("pointercancel", onUp);
    },
    onClickCapture: (e: React.MouseEvent) => { if (justDragged.current) { e.preventDefault(); e.stopPropagation(); } },
    onKeyDown: (e: React.KeyboardEvent<HTMLElement>) => {
      const d = { ArrowLeft: [-16, 0], ArrowRight: [16, 0], ArrowUp: [0, -16], ArrowDown: [0, 16] }[e.key];
      if (!wide || !e.altKey || !d) return;
      e.preventDefault();
      const cur = pos[id] ?? { x: 0, y: 0 };
      const n = move(id, e.currentTarget, cur.x + d[0]!, cur.y + d[1]!);
      if (n) persist({ ...pos, [id]: n });
    },
  });
  const moved = Object.keys(pos).length > 0;
  const node = (id: Sel, icon: IconName, title: string, sub: string) => (
    <button key={id} data-node={id} {...drag(id)} className={`ab-node${sel === id ? " on" : ""}`} aria-pressed={sel === id} onClick={() => setSel(id)}>
      <span className="ab-ico" aria-hidden><Icon name={icon} size={16} /></span>
      <span><b>{title}</b><small>{sub}</small></span>
    </button>
  );
  const mode = b.policy.approvals?.mode;
  return (
    <div className="ab-grid">
      <div className={`ab-canvas${wide ? " wide" : ""}`} ref={box}>
        {wide && moved && <button type="button" className="btn ab-reset" onClick={() => { setPos({}); persist({}); }}>{tr("Réinitialiser la disposition")}</button>}
        <svg className="ab-edges" aria-hidden>
          {edges.map(([x1, y1, x2, y2], i) => {
            const mx = (x1 + x2) / 2;
            return <path key={i} d={`M${x1},${y1} C${mx},${y1} ${mx},${y2} ${x2},${y2}`} />;
          })}
        </svg>
        <div className="ab-col">
          {node("model", "bolt", tr("Modèle"), b.model || tr("modèle global"))}
          {node("rights", "shield", tr("Droits"), mode ? tr("approbations : {0}", mode) : tr("hérités du global"))}
          {node("tools", "tool", tr("Outils"), b.policy.tools?.toolsets ? tr("{0} groupe(s) sur {1}", b.policy.tools.toolsets.length, b.toolsets.length) : tr("tous les groupes"))}
          {node("memory", "brain", tr("Mémoire"), b.memory.per_profile ? tr("propre à l'agent") : tr("partagée"))}
        </div>
        <div className="ab-col mid">
          <button data-node="agent" {...drag("agent")} className={`ab-node hub${sel === "agent" ? " on" : ""}`} aria-pressed={sel === "agent"} onClick={() => setSel("agent")}>
            <AgentAvatar name={b.name} size={40} />
            <span><b>{agentName(b.name, b.display_name)}</b><small>{b.description || tr("Identité et personnalité")}</small></span>
          </button>
        </div>
        <div className="ab-col">
          {node("skills", "layers", tr("Skills"), tr("{0} actif(s) sur {1}", b.skills.filter((k) => k.enabled).length, b.skills.length))}
          {node("mcp", "globe", tr("Serveurs MCP"), b.mcp.own ? tr("{0} choisi(s)", b.mcp.own.length) : tr("ceux du global ({0})", b.mcp.global.length))}
          {node("http", "code", tr("Outils personnalisés"), tr("{0} appel(s) HTTP", Object.keys(b.http_tools).length))}
          {b.subagents.map((s) => node(`sub:${s.name}`, "user", s.name, s.description))}
          {node(NEW as Sel, "plus", tr("Sous-agent"), tr("Ajouter un spécialiste"))}
        </div>
      </div>
      <aside className="ab-inspector panel form">
        {sel === "agent" && <AgentForm b={b} onDone={onDone} onFail={onFail} />}
        {sel === "model" && <ModelForm b={b} onDone={onDone} onFail={onFail} />}
        {sel === "rights" && <RightsForm b={b} onDone={onDone} onFail={onFail} />}
        {sel === "tools" && <ToolsForm b={b} onDone={onDone} onFail={onFail} />}
        {sel === "skills" && <SkillsForm b={b} onDone={onDone} onFail={onFail} />}
        {sel === "mcp" && <McpForm b={b} onDone={onDone} onFail={onFail} />}
        {sel === "http" && <HttpToolsForm key={JSON.stringify(b.http_tools)} b={b} onDone={onDone} onFail={onFail} />}
        {sel === "memory" && <MemoryInfo b={b} />}
        {sel.startsWith("sub:") && <SubForm key={sel} b={b} id={sel.slice(4)} onDone={(m) => { onDone(m); }} onFail={onFail} onGone={() => setSel("agent")} />}
      </aside>
    </div>
  );
}

function AgentForm({ b, onDone, onFail }: Common) {
  const [soul, setSoul] = useState(b.soul);
  const [desc, setDesc] = useState(b.description ?? "");
  return (
    <form className="stack" onSubmit={(e) => {
      e.preventDefault();
      saveMeta(b.name, { description: desc }, b).then(() => writeSoul(b.name, soul, b.soul)).then(() => onDone(tr("Agent enregistré."))).catch(onFail);
    }}>
      <div className="card-title">{tr("Identité")}</div>
      <label className="field">{tr("Description")}<input className="input" value={desc} maxLength={200} onChange={(e) => setDesc(e.target.value)} /></label>
      <label className="field">{tr("Personnalité (SOUL.md)")}<textarea className="input mono" rows={12} value={soul} onChange={(e) => setSoul(e.target.value)} /></label>
      <button className="btn primary">{tr("Enregistrer")}</button>
    </form>
  );
}

function ModelForm({ b, onDone, onFail }: Common) {
  const [m, setM] = useState(b.model ?? "");
  return (
    <form className="stack" onSubmit={(e) => { e.preventDefault(); saveMeta(b.name, { model: m }, b).then(() => onDone(tr("Modèle enregistré."))).catch(onFail); }}>
      <div className="card-title">{tr("Modèle")}</div>
      {b.is_default ? <p className="muted small">{tr("Le modèle de l'agent par défaut se règle dans Réglages › Modèles.")}</p> : (
        <>
          <label className="field">{tr("Modèle par défaut de l'agent")}
            <select className="input" value={m} onChange={(e) => setM(e.target.value)}>
              <option value="">{tr("— modèle global —")}</option>
              {b.choices.models.map((x) => <option key={x}>{x}</option>)}
            </select>
          </label>
          <button className="btn primary">{tr("Enregistrer")}</button>
        </>
      )}
    </form>
  );
}

function RightsForm({ b, onDone, onFail }: Common) {
  const [p, setP] = useState<Policy>(b.policy);
  const [diff, setDiff] = useState<DiffLine[] | null>(null);
  const [widens, setWidens] = useState<string[]>([]);
  const [ack, setAck] = useState(false);
  const set = (v: Policy) => { setP(v); setDiff(null); setAck(false); };
  const tl = p.tools ?? {};
  const setTools = (t: NonNullable<Policy["tools"]>) => set({ ...p, tools: Object.keys(t).length ? t : undefined });
  const clean = <K extends keyof NonNullable<Policy["tools"]>>(k: K, v: NonNullable<Policy["tools"]>[K] | undefined) => {
    const { [k]: _old, ...rest } = tl;
    setTools(v === undefined ? rest : { ...rest, [k]: v });
  };
  const allowed = p.models?.allowed ?? [];
  if (b.is_default) return <p className="muted small">{tr("Les droits de l'agent par défaut sont ceux de la configuration globale.")}</p>;
  return (
    <form className="stack" onSubmit={(e) => {
      e.preventDefault();
      if (!diff) {
        savePolicy(b.name, { policy: p }, true, false, b.policy_yaml).then((r) => { setDiff(lineDiff(r.before, r.after)); setWidens(r.widens ?? []); setAck(false); }).catch(onFail);
      } else {
        if (widens.length && !ack) return onFail(new Error(tr("Cochez la confirmation pour élargir les droits.")));
        savePolicy(b.name, { policy: p }, false, ack, b.policy_yaml).then(() => { setDiff(null); setWidens([]); onDone(tr("Droits enregistrés (consignés au journal d'audit).")); }).catch(onFail);
      }
    }}>
      <div className="card-title">{tr("Droits")} <Info about={tr("Droits")}>{tr("Ces réglages remplacent ceux de la configuration globale, dans les deux sens. Les dossiers, le plafond réseau du démon et le plancher de sécurité restent bornés par l'administrateur.")}</Info></div>
      <label className="field">{tr("Approbations")}
        <select className="input" value={p.approvals?.mode ?? ""} onChange={(e) => set({ ...p, approvals: { ...p.approvals, mode: e.target.value || undefined } })}>
          <option value="">{tr("— hérité —")}</option>
          <option value="manual">{tr("manuel (une carte par action à risque)")}</option>
          <option value="smart">{tr("intelligent")}</option>
          <option value="off">{tr("sans carte")}</option>
        </select>
      </label>
      <label className="field">{tr("Réseau")}
        <select className="input" value={tl.network?.mode ?? ""} onChange={(e) => clean("network", e.target.value ? { mode: e.target.value as "deny" | "allowlist" | "open", allow: tl.network?.allow ?? [] } : undefined)}>
          <option value="">{tr("— hérité ({0}) —", b.global_policy.network)}</option>
          <option value="deny">{tr("aucun accès")}</option>
          <option value="allowlist">{tr("hôtes déclarés seulement")}</option>
          <option value="open">{tr("ouvert")}</option>
        </select>
      </label>
      {tl.network?.mode === "allowlist" && (
        <label className="field">{tr("Hôtes permis (un par ligne)")}
          <textarea className="input mono" rows={3} value={(tl.network.allow ?? []).join("\n")} onChange={(e) => clean("network", { mode: "allowlist", allow: e.target.value.split("\n").map((x) => x.trim()).filter(Boolean) })} />
        </label>
      )}
      <label className="field">{tr("Installation de paquets")}
        <select className="input" value={tl.packages ?? ""} onChange={(e) => clean("packages", (e.target.value || undefined) as "deny" | "approve" | undefined)}>
          <option value="">{tr("— hérité ({0}) —", b.global_policy.packages)}</option>
          <option value="deny">{tr("refusée")}</option>
          <option value="approve">{tr("avec une carte à chaque fois")}</option>
        </select>
      </label>
      {!!b.global_roots.length && (
        <fieldset className="field"><legend>{tr("Dossiers de l'hôte")} <Info about={tr("Dossiers de l'hôte")}>{tr("Les dossiers viennent de la configuration globale ; un agent n'en reçoit jamais plus ni en écriture là où le global est en lecture.")}</Info></legend>
          <label className="check"><input type="checkbox" checked={!tl.roots} onChange={(e) => clean("roots", e.target.checked ? undefined : b.global_roots.map((r) => ({ name: r.name, mode: r.mode })))} /> {tr("Tous ceux du global")}</label>
          {tl.roots && b.global_roots.map((g) => {
            const cur = tl.roots?.find((r) => r.name === g.name);
            return (
              <div className="row" key={g.name}>
                <label className="check"><input type="checkbox" checked={!!cur} onChange={(e) => clean("roots", e.target.checked ? [...(tl.roots ?? []), { name: g.name, mode: "ro" }] : (tl.roots ?? []).filter((r) => r.name !== g.name))} /> {g.name}</label>
                {cur && (
                  <select className="input" value={cur.mode ?? "ro"} onChange={(e) => clean("roots", (tl.roots ?? []).map((r) => (r.name === g.name ? { ...r, mode: e.target.value as "ro" | "rw" } : r)))}>
                    <option value="ro">{tr("lecture")}</option>
                    {g.mode === "rw" && <option value="rw">{tr("lecture et écriture")}</option>}
                  </select>
                )}
              </div>
            );
          })}
        </fieldset>
      )}
      <fieldset className="field"><legend>{tr("Modèles permis")}</legend>
        {b.choices.models.map((x) => (
          <label key={x} className="check"><input type="checkbox" checked={allowed.includes(x)} onChange={(e) => {
            const next = e.target.checked ? [...allowed, x] : allowed.filter((y) => y !== x);
            set({ ...p, models: next.length ? { allowed: next } : undefined });
          }} /> {x}</label>
        ))}
        <small className="muted">{tr("Aucun coché : tous.")}</small>
      </fieldset>
      {diff && (changed(diff) ? <DiffView lines={diff} /> : <p className="muted small">{tr("Aucun changement.")}</p>)}
      {diff && widens.length > 0 && (
        <div className="ab-warn" role="alert">
          <b>{tr("Cette modification élargit les droits de l'agent :")}</b>
          <ul>{widens.map((w) => <li key={w}>{w}</li>)}</ul>
          <label className="check"><input type="checkbox" checked={ack} onChange={(e) => setAck(e.target.checked)} /> {tr("Je confirme : l'agent pourra faire plus qu'avant.")}</label>
        </div>
      )}
      <button className="btn primary">{diff ? tr("Confirmer et enregistrer") : tr("Voir les changements")}</button>
      <p className="muted small">{tr("Autres réglages (hooks, commandes à identifiants) : onglet Source.")}</p>
    </form>
  );
}

function ToolsForm({ b, onDone, onFail }: Common) {
  const all = b.toolsets.map((t) => t.name);
  const [sel, setSel] = useState<string[] | null>(b.policy.tools?.toolsets ?? null);
  if (b.is_default) return <p className="muted small">{tr("Les outils de l'agent par défaut sont ceux de la configuration globale.")}</p>;
  return (
    <form className="stack" onSubmit={(e) => {
      e.preventDefault();
      const tools = { ...(b.policy.tools ?? {}) };
      if (sel) tools.toolsets = sel; else delete tools.toolsets;
      savePolicy(b.name, { policy: { ...b.policy, tools: Object.keys(tools).length ? tools : undefined } }, false, false, b.policy_yaml).then(() => onDone(tr("Outils enregistrés (nouvelles conversations)."))).catch(onFail);
    }}>
      <div className="card-title">{tr("Outils")} <Info about={tr("Outils")}>{tr("Un groupe décoché n'est pas proposé aux nouvelles conversations de l'agent. Un agent ne reçoit jamais un outil que le serveur ne met pas à sa disposition.")}</Info></div>
      <label className="check"><input type="checkbox" checked={sel === null} onChange={(e) => setSel(e.target.checked ? null : all)} /> {tr("Tous les groupes d'outils")}</label>
      {sel && b.toolsets.map((t) => (
        <label key={t.name} className="check" title={t.tools.join(", ")}>
          <input type="checkbox" checked={sel.includes(t.name)} onChange={(e) => setSel(e.target.checked ? [...sel, t.name] : sel.filter((x) => x !== t.name))} /> {toolsetLabel(t.name, t.label)} <small className="muted">{t.tools.join(", ")}</small>
        </label>
      ))}
      <button className="btn primary">{tr("Enregistrer")}</button>
    </form>
  );
}

function SkillsForm({ b, onDone, onFail }: Common) {
  const [off, setOff] = useState<string[]>(b.skills.filter((k) => !k.enabled).map((k) => k.name));
  const [q, setQ] = useState("");
  const shown = b.skills.filter((k) => !q || k.name.includes(q.toLowerCase()) || k.description.toLowerCase().includes(q.toLowerCase()));
  return (
    <form className="stack" onSubmit={(e) => { e.preventDefault(); saveSkills(b.name, off, b.skills.filter((s) => !s.enabled).map((s) => s.name)).then(() => onDone(tr("Skills enregistrés (nouvelles conversations)."))).catch(onFail); }}>
      <div className="card-title">{tr("Skills")}</div>
      <input className="input" data-free value={q} placeholder={tr("Filtrer")} aria-label={tr("Filtrer")} onChange={(e) => setQ(e.target.value)} />
      <div className="row-actions">
        <button type="button" className="btn ghost" onClick={() => setOff([])}>{tr("Tout activer")}</button>
        <button type="button" className="btn ghost" onClick={() => setOff(b.skills.map((k) => k.name))}>{tr("Tout désactiver")}</button>
      </div>
      <div className="ab-list">
        {shown.map((k) => (
          <label key={k.name} className="check" title={k.description}>
            <input type="checkbox" checked={!off.includes(k.name)} onChange={(e) => setOff(e.target.checked ? off.filter((x) => x !== k.name) : [...off, k.name])} /> {k.name} <small className="muted">{k.description}</small>
          </label>
        ))}
        {!shown.length && <p className="muted small">{tr("Aucun skill.")}</p>}
      </div>
      <button className="btn primary">{tr("Enregistrer")}</button>
    </form>
  );
}

/** `serveur/outil` ou `serveur/*` laisse-t-il passer cet outil ? */
const patternAllows = (list: string[], server: string, tool: string) => list.some((p) => p === `${server}/*` || p === `${server}/${tool}`);

function McpForm({ b, onDone, onFail }: Common) {
  const [sel, setSel] = useState<string[] | null>(b.mcp.own);
  const [own, setOwn] = useState<string[] | null>(b.policy.tools?.mcp_tools ?? null);
  if (b.is_default) return <p className="muted small">{tr("Les serveurs MCP de l'agent par défaut sont ceux de la configuration globale.")}</p>;
  // Ce que l'administrateur laisse à cet agent : les outils encore activés, dans la liste qu'il lui a donnée.
  const offered = (b.mcp.catalog ?? [])
    .filter((c) => (sel ?? b.mcp.global).includes(c.server))
    .map((c) => ({ server: c.server, tools: c.tools.filter((t) => !b.mcp.ceiling || patternAllows(b.mcp.ceiling, c.server, t)) }))
    .filter((c) => c.tools.length);
  const has = (p: string) => !!own?.includes(p);
  const flip = (p: string, on: boolean) => setOwn(on ? [...(own ?? []), p] : (own ?? []).filter((x) => x !== p));
  const saveTools = () => {
    const tools: Record<string, unknown> = { ...(b.policy.tools ?? {}) };
    if (own) tools.mcp_tools = own; else delete tools.mcp_tools;
    return savePolicy(b.name, { policy: { ...b.policy, tools: Object.keys(tools).length ? tools : undefined } }, false, false, b.policy_yaml);
  };
  return (
    <form className="stack" onSubmit={(e) => { e.preventDefault(); saveMcp(b.name, sel, b.mcp.own).then(saveTools).then(() => onDone(tr("Serveurs MCP enregistrés (nouvelles conversations)."))).catch(onFail); }}>
      <div className="card-title">{tr("Serveurs MCP")} <Info about={tr("Serveurs MCP")}>{tr("On choisit parmi les serveurs déclarés par l'administrateur ; leur programme et leurs clés ne se modifient pas ici.")}</Info></div>
      {b.mcp.error && <p className="err" role="alert">{b.mcp.error}</p>}
      <label className="check"><input type="checkbox" checked={sel === null} onChange={(e) => setSel(e.target.checked ? null : [...b.mcp.global])} /> {tr("Ceux de la configuration globale")}</label>
      {sel && b.mcp.global.map((n) => (
        <label key={n} className="check"><input type="checkbox" checked={sel.includes(n)} onChange={(e) => setSel(e.target.checked ? [...sel, n] : sel.filter((x) => x !== n))} /> {n}</label>
      ))}
      {!b.mcp.global.length && <p className="muted small">{tr("Aucun serveur MCP déclaré : ajoutez-les dans Réglages › MCP.")}</p>}
      <div className="card-title">{tr("Outils MCP")} <Info about={tr("Outils MCP")}>{offered.length ? tr("On ne peut que restreindre : un outil absent de la liste de l'administrateur reste inaccessible.") : tr("Testez les serveurs dans Réglages › MCP, ou l'administrateur n'en a laissé aucun à cet agent.")}</Info></div>
      {!offered.length ? (
        <p className="muted small">{tr("Aucun outil à choisir.")}</p>
      ) : (
        <>
          <label className="check"><input type="checkbox" checked={own === null} onChange={(e) => setOwn(e.target.checked ? null : offered.flatMap((c) => c.tools.map((t) => `${c.server}/${t}`)))} /> {tr("Tous ceux que l'administrateur me laisse")}</label>
          {own !== null && offered.map((c) => (
            <div key={c.server} className="tool-group">
              <b>{c.server}</b>
              <ul className="tool-list">
                {c.tools.map((t) => (
                  <li key={t}><label className="check"><input type="checkbox" checked={has(`${c.server}/${t}`) || has(`${c.server}/*`)} disabled={has(`${c.server}/*`)} onChange={(e) => flip(`${c.server}/${t}`, e.target.checked)} /> <code>{t}</code></label></li>
                ))}
              </ul>
            </div>
          ))}
        </>
      )}
      <button className="btn primary">{tr("Enregistrer")}</button>
    </form>
  );
}

function MemoryInfo({ b }: { b: Builder }) {
  const m = b.memory;
  const bar = (label: string, n: number | null, lim: number, on: boolean) => (
    <div key={label}>
      <small>{label} {on ? (n === null ? "" : `${n} / ${lim}`) : tr("désactivée")}</small>
      {on && n !== null && <div className="ab-meter"><span style={{ width: `${Math.min(100, Math.round((n * 100) / lim))}%` }} /></div>}
    </div>
  );
  return (
    <div className="stack">
      <div className="card-title">{tr("Mémoire")}</div>
      <p className="muted small">{m.per_profile ? tr("Cet agent a sa propre mémoire.") : tr("Mémoire partagée par tous les agents.")}</p>
      {bar("MEMORY.md", m.memory_chars, m.memory_limit, m.memory_enabled)}
      {bar("USER.md", m.user_chars, m.user_limit, m.user_enabled)}
      <p className="muted small">{m.review_interval ? tr("Mémorisation automatique : tous les {0} tours.", m.review_interval) : tr("Mémorisation automatique désactivée.")}</p>
      <a className="btn" href={`/memory/?profile=${encodeURIComponent(b.name)}`}>{tr("Ouvrir la mémoire")}</a>
    </div>
  );
}

function SubForm({ b, id, onDone, onFail, onGone }: Common & { id: string; onGone: () => void }) {
  const cur = b.subagents.find((s) => s.name === id);
  const [n, setN] = useState(cur?.name ?? "");
  const parsed = cur ? parseSubagent(cur.text) : emptySub();
  const [f, setF] = useState<SubForm>(parsed ?? emptySub());
  const [bad, setBad] = useState("");
  if (!parsed) return <p className="muted small">{tr("À modifier dans l'onglet Source.")}</p>;
  const upd = (p: Partial<SubForm>) => { setF({ ...f, ...p }); setBad(""); };
  const text = buildSubagent(f);
  return (
    <form className="stack" onSubmit={(e) => {
      e.preventDefault();
      validateSubagent(b.name, n, text)
        .then((v) => v.ok ? saveSubagent(b.name, n, text).then(() => onDone(tr("Sous-agent enregistré."))) : setBad(v.subagent?.error ?? ""))
        .catch(onFail);
    }}>
      <div className="card-title">{cur ? tr("Sous-agent") : tr("Nouveau sous-agent")}</div>
      <label className="field">{tr("Nom")}<input className="input" value={n} disabled={!!cur} placeholder="reviewer" pattern="[a-z0-9_\-]{1,40}" onChange={(e) => setN(e.target.value)} /></label>
      <label className="field">{tr("Quand l'utiliser (lu par l'agent principal)")}<input className="input" value={f.description} onChange={(e) => upd({ description: e.target.value })} /></label>
      <fieldset className="field"><legend>{tr("Outils")}</legend>
        {b.choices.toolsets.map((t) => (
          <label key={t} className="check"><input type="checkbox" checked={f.tools.includes(t)} onChange={(e) => upd({ tools: e.target.checked ? [...f.tools, t] : f.tools.filter((x) => x !== t) })} /> {t}</label>
        ))}
        <small className="muted">{tr("Aucun coché : tous. Un sous-agent ne peut que retirer des outils.")}</small>
      </fieldset>
      <label className="field">{tr("Modèle")}
        <select className="input" value={f.model} onChange={(e) => upd({ model: e.target.value })}>
          <option value="">{tr("— celui des sous-agents —")}</option>
          {b.choices.models.map((x) => <option key={x}>{x}</option>)}
        </select>
      </label>
      <label className="field">{tr("Tours d'outils au plus")}<input className="input" type="number" min={1} max={b.choices.max_rounds} value={f.maxRounds} onChange={(e) => upd({ maxRounds: e.target.value })} /></label>
      <label className="field">{tr("Rôle")}<textarea className="input mono" rows={8} value={f.role} onChange={(e) => upd({ role: e.target.value })} /></label>
      {bad && <p className="err" role="alert">{bad}</p>}
      <div className="row-actions">
        <button className="btn primary" disabled={!n || !f.role.trim()}>{tr("Enregistrer")}</button>
        {cur && <button type="button" className="btn danger" onClick={() => void askConfirm({ title: tr("Supprimer le sous-agent « {0} » ?", n), ok: tr("Supprimer"), danger: true }).then((ok) => void (ok && deleteSubagent(b.name, n).then(() => { onGone(); onDone(tr("Sous-agent supprimé.")); }).catch(onFail)))}>{tr("Supprimer")}</button>}
      </div>
    </form>
  );
}

/** Vue source : les fichiers de l'agent tels quels, avec validation et différences avant d'écrire. */
function Source({ b, onDone, onFail, leave }: Common & { leave: (go: () => void) => void }) {
  type File = { id: string; label: string; text: string };
  const files: File[] = [
    { id: "soul", label: "SOUL.md", text: b.soul },
    ...(b.is_default ? [] : [{ id: "policy", label: tr("config.yaml (droits)"), text: b.policy_yaml }]),
    { id: "tests", label: "tests.yaml", text: b.tests },
    ...b.subagents.map((s) => ({ id: `sub:${s.name}`, label: `agents/${s.name}.md`, text: s.text })),
  ];
  const [id, setId] = useState("soul");
  const file = files.find((f) => f.id === id) ?? files[0]!;
  const [text, setText] = useState(file.text);
  const [diff, setDiff] = useState<DiffLine[] | null>(null);
  const [bad, setBad] = useState("");
  // The text the server held when the person last saw it: a write is refused if it holds another one.
  const [from, setFrom] = useState(file.text);
  useEffect(() => { setText(file.text); setFrom(file.text); setDiff(null); setBad(""); }, [file.text, file.id]);
  const write = () => {
    if (id === "soul") return writeSoul(b.name, text, from);
    if (id === "policy") return savePolicy(b.name, { yaml: text }, false, false, from);
    if (id === "tests") return saveTests(b.name, text, from);
    return saveSubagent(b.name, id.slice(4), text, from);
  };
  /** Someone else saved first: shows what separates their text from this one; saving again then replaces it. */
  const changedMeanwhile = async (e: unknown) => {
    if (!(e instanceof HttpError) || e.status !== 409) return onFail(e);
    const now = await loadBuilder(b.name);
    const theirs = id === "soul" ? now.soul : id === "policy" ? now.policy_yaml : id === "tests" ? now.tests : (now.subagents.find((s) => `sub:${s.name}` === id)?.text ?? "");
    setFrom(theirs);
    setDiff(lineDiff(theirs, text));
    setBad(tr("Quelqu'un a modifié ce fichier entre-temps. Voici ce qui sépare sa version (-) de la vôtre (+) : enregistrer remplace la sienne."));
  };
  const check = () => {
    setBad("");
    const done = () => setDiff(lineDiff(from, text));
    if (id === "policy") return savePolicy(b.name, { yaml: text }, true).then(done);
    if (id.startsWith("sub:")) return validateSubagent(b.name, id.slice(4), text).then((v) => (v.ok ? done() : setBad(v.subagent?.error ?? "")));
    return Promise.resolve(done());
  };
  return (
    <div className="ab-source panel form">
      <div className="ab-files" role="tablist">
        {files.map((f) => <button key={f.id} role="tab" aria-selected={f.id === id} className={f.id === id ? "on" : ""} onClick={() => f.id !== id && leave(() => setId(f.id))}>{f.label}</button>)}
      </div>
      <textarea className="input mono" rows={18} spellCheck={false} aria-label={file.label} value={text} onChange={(e) => { setText(e.target.value); setDiff(null); }} />
      {id === "tests" && text.trim() === "" && (
        <div><button type="button" className="btn" onClick={() => { setText(testTemplate(b.name)); setDiff(null); }}>{tr("Commencer avec trois exemples")}</button></div>
      )}
      {text.trim() !== "" && (
        <details className="ab-preview">
          <summary className="small">{tr("Aperçu en couleurs")}</summary>
          <Markdown text={fenced(text, id === "policy" || id === "tests" ? "yaml" : "markdown")} />
        </details>
      )}
      {bad && <p className="err" role="alert">{bad}</p>}
      {diff && (changed(diff) ? <DiffView lines={diff} /> : <p className="muted small">{tr("Aucun changement.")}</p>)}
      <div className="row-actions">
        <button className="btn" onClick={() => void check().catch((e) => setBad(errorText(e)))}>{tr("Valider et comparer")}</button>
        <button className="btn primary" disabled={!diff || !changed(diff)} onClick={() => void write().then(() => onDone(tr("Enregistré."))).catch((e) => changedMeanwhile(e).catch(onFail))}>{tr("Enregistrer")}</button>
      </div>
    </div>
  );
}

function HttpToolsForm({ b, onDone, onFail }: Common) {
  const [tools, setTools] = useState<Record<string, HttpTool>>(b.http_tools);
  const names = Object.keys(tools);
  const [cur, setCur] = useState<string | null>(names[0] ?? null);
  const [newName, setNewName] = useState("");
  const t = cur ? tools[cur] : undefined;
  const set = (patch: Partial<HttpTool>) => cur && t && setTools({ ...tools, [cur]: { ...t, ...patch } });
  const add = () => {
    const n = newName.trim();
    if (!/^[a-z][a-z0-9_]{0,39}$/.test(n) || tools[n]) return onFail(new Error(tr("Nom : a-z, 0-9 et _, commence par une lettre, unique.")));
    setTools({ ...tools, [n]: emptyHttpTool() });
    setCur(n);
    setNewName("");
  };
  const drop = () => {
    if (!cur) return;
    const { [cur]: _gone, ...rest } = tools;
    setTools(rest);
    setCur(Object.keys(rest)[0] ?? null);
  };
  const headers = t ? Object.entries(t.headers) : [];
  const setHeaders = (h: [string, string][]) => set({ headers: Object.fromEntries(h.filter(([k]) => k.trim())) });
  return (
    <form className="stack" onSubmit={(e) => { e.preventDefault(); saveHttpTools(b.name, tools, b.http_tools).then(() => onDone(tr("Outils personnalisés enregistrés (nouvelles conversations)."))).catch(onFail); }}>
      <div className="card-title">{tr("Outils personnalisés")} <Info about={tr("Outils personnalisés")}>{tr("Un appel HTTP nommé que l'agent peut faire. L'adresse et les en-têtes sont figés ici ; l'agent ne fournit que les valeurs des paramètres. Chaque appel demande une approbation.")}</Info></div>
      {names.length > 0 && (
        <div className="seg" role="group" aria-label={tr("Outils personnalisés")}>
          {names.map((n) => <button type="button" key={n} aria-pressed={n === cur} onClick={() => setCur(n)}>{n}</button>)}
        </div>
      )}
      <div className="ab-line">
        <input className="input" value={newName} placeholder={tr("nom_du_nouvel_outil")} aria-label={tr("Nom du nouvel outil")} onChange={(e) => setNewName(e.target.value)} />
        <button type="button" className="btn" onClick={add}>{tr("Ajouter")}</button>
      </div>
      {t && cur && (
        <>
          <label>{tr("Description (quand l'utiliser)")}<input className="input" value={t.description} maxLength={200} onChange={(e) => set({ description: e.target.value })} /></label>
          <div className="ab-line">
            <label>{tr("Méthode")}
              <select className="input" value={t.method} onChange={(e) => set({ method: e.target.value as HttpTool["method"] })}>
                <option>GET</option><option>POST</option><option>DELETE</option>
              </select>
            </label>
            <label>{tr("Délai (s)")}<input className="input" type="number" min={1} max={60} value={t.timeout_s} onChange={(e) => set({ timeout_s: Number(e.target.value) || 20 })} /></label>
          </div>
          <label>{tr("Adresse (https, paramètres en {{nom}} après l'hôte)")}<input className="input" value={t.url} placeholder="https://api.exemple.com/v1/meteo?ville={{ville}}" onChange={(e) => set({ url: e.target.value })} /></label>
          <div className="card-title">{tr("Paramètres")}</div>
          {t.params.map((p, i) => (
            <div className="ab-pair" key={i}>
              <input className="input" value={p.name} placeholder={tr("nom")} aria-label={tr("nom")} onChange={(e) => set({ params: t.params.map((x, j) => (j === i ? { ...x, name: e.target.value } : x)) })} />
              <input className="input" value={p.description} placeholder={tr("description")} aria-label={tr("description")} onChange={(e) => set({ params: t.params.map((x, j) => (j === i ? { ...x, description: e.target.value } : x)) })} />
              <label className="check"><input type="checkbox" checked={p.required} onChange={(e) => set({ params: t.params.map((x, j) => (j === i ? { ...x, required: e.target.checked } : x)) })} />{tr("requis")}</label>
              <button type="button" className="icon-btn" aria-label={tr("Retirer")} title={tr("Retirer")} onClick={() => set({ params: t.params.filter((_, j) => j !== i) })}><Icon name="close" size={14} /></button>
            </div>
          ))}
          <button type="button" className="btn" onClick={() => set({ params: [...t.params, { name: "", description: "", required: true }] })}><Icon name="plus" size={14} /> {tr("Paramètre")}</button>
          <div className="card-title">{tr("En-têtes")} <Info about={tr("En-têtes")}>{tr("Les secrets s'écrivent ${NOM} : la valeur reste dans le fichier .env du serveur, jamais ici ni dans la conversation.")}</Info></div>
          {headers.map(([k, v], i) => (
            <div className="ab-pair" key={i}>
              <input className="input" value={k} placeholder="Authorization" aria-label={tr("nom")} onChange={(e) => setHeaders(headers.map((h, j) => (j === i ? [e.target.value, h[1]] : h)))} />
              <input className="input" value={v} placeholder="Bearer ${MA_CLE}" aria-label={tr("valeur")} onChange={(e) => setHeaders(headers.map((h, j) => (j === i ? [h[0], e.target.value] : h)))} />
              <button type="button" className="icon-btn" aria-label={tr("Retirer")} title={tr("Retirer")} onClick={() => setHeaders(headers.filter((_, j) => j !== i))}><Icon name="close" size={14} /></button>
            </div>
          ))}
          <button type="button" className="btn" onClick={() => set({ headers: { ...t.headers, "": "" } })}><Icon name="plus" size={14} /> {tr("En-tête")}</button>
          {t.method === "POST" && (
            <label>{tr("Corps JSON (modèle)")}<textarea className="input mono" rows={4} spellCheck={false} value={t.body ?? ""} placeholder={'{"texte": "{{message}}"}'} onChange={(e) => set({ body: e.target.value || null })} /></label>
          )}
          <button type="button" className="btn danger" onClick={drop}>{tr("Supprimer cet outil")}</button>
        </>
      )}
      <button className="btn primary">{tr("Enregistrer")}</button>
    </form>
  );
}

function TestItem({ item }: { item: Item }) {
  if (item.kind === "user") return <div className="msg user"><div className="bubble">{item.text}</div></div>;
  if (item.kind === "assistant") return <div className="msg assistant">{item.text && <Markdown text={item.text} />}{item.streaming && <span className="caret" aria-hidden />}</div>;
  if (item.kind === "tool") return <ToolView tool={item} />;
  return <div className={`note ${item.level}`}>{item.text}</div>;
}

/** Panneau de test : une vraie conversation avec l'agent TEL QU'IL EST ENREGISTRÉ, outils appelés et cartes visibles. */
function TestPanel({ b }: { b: Builder }) {
  const conv = useSharedConversation();
  return <ConversationScope conv={conv}><TestInner b={b} /></ConversationScope>;
}

function TestInner({ b }: { b: Builder }) {
  const conv = useConv();
  const st = useConvState();
  const [text, setText] = useState("");
  const end = useRef<HTMLDivElement>(null);
  useEffect(() => { conv.startDraft({ profile: b.name }); }, [conv, b.name]);
  useEffect(() => { end.current?.scrollIntoView({ block: "end" }); }, [st.items.length, st.cards.length, st.running]);
  const send = () => {
    const t = text.trim();
    if (!t || st.running) return;
    setText("");
    void conv.ensure().then(() => conv.send(t)).catch((e) => { setText((d) => d || t); conv.note(errorText(e), "error"); });
  };
  const tools = st.items.filter((i) => i.kind === "tool").length;
  return (
    <div className="ab-test panel">
      <div className="row between">
        <div className="card-title">{tr("Tester {0}", agentName(b.name, b.display_name))} <Info about={tr("Tester {0}", agentName(b.name, b.display_name))}>{tr("Une vraie conversation avec l'agent tel qu'il est enregistré (enregistrez d'abord vos changements) : ses outils, ses cartes d'approbation et ses sous-agents agissent pour de bon. Elle apparaît ensuite dans l'historique.")}</Info></div>
        <button type="button" className="btn" onClick={() => conv.startDraft({ profile: b.name })}>{tr("Nouveau test")}</button>
      </div>
      <p className="muted small">{tr("Une vraie conversation : ses outils agissent pour de bon.")}</p>
      <div className="ab-test-log" aria-live="polite">
        {st.items.map((it) => <TestItem key={it.id} item={it} />)}
        {st.cards.map((c, i) => c.kind === "approval" ? <ApprovalView key={c.id} card={c} active={i === 0} /> : null)}
        {!st.items.length && <p className="muted small">{tr("Écrivez un message pour essayer l'agent.")}</p>}
        <div ref={end} />
      </div>
      <form className="row" onSubmit={(e) => { e.preventDefault(); send(); }}>
        <textarea className="input" rows={2} value={text} placeholder={tr("Un message de test…")} aria-label={tr("Un message de test…")}
          onChange={(e) => setText(e.target.value)} onKeyDown={(e) => { if (e.key === "Enter" && !e.shiftKey) { e.preventDefault(); send(); } }} />
        {st.running
          ? <button type="button" className="btn" onClick={() => void conv.interrupt()}>{tr("Arrêter")}</button>
          : <button className="btn primary" disabled={!text.trim()}>{tr("Envoyer")}</button>}
      </form>
      {tools > 0 && <small className="muted">{tr("{0} appel(s) d'outil dans ce test", tools)}</small>}
    </div>
  );
}
