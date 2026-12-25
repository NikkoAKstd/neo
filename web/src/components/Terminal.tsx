"use client";

import { tr } from "@/lib/i18n";
import { useRouter } from "next/navigation";
import { useEffect, useMemo, useRef, useState } from "react";
import {
  COMMANDS,
  NATIVE,
  approvalChoice,
  approvalPrompt,
  clarifyAnswer,
  clarifyPrompt,
  matchSessionId,
  parseInput,
  usageLines,
} from "@/lib/cli";
import { decimal } from "@/lib/numbers";
import { apiJson } from "@/lib/api";
import type { Item, NoteLevel, SessionRow } from "@/lib/conversation";
import { ago, listSessions, sessionLabel } from "@/lib/sessions";
import { G, MARK, WORD, cardLines, markPixels, wordPixels, type Pixel } from "@/lib/theme";
import { APPROVAL_LEVELS } from "./ComposerControls";
import { useConv, useConvState } from "@/lib/useConversation";
import { resultText } from "./ToolView";

/** Le nom d'un mode d'autonomie, le même que dans la zone de saisie du chat. */
const approvalLabel = (mode?: string): string => APPROVAL_LEVELS.find((m) => m.value === mode)?.label ?? mode ?? "—";

/** Mappe reasoning_effort → label court. */
function effortLabel(effort?: string): string {
  if (!effort || effort === "none") return "—";
  return effort.charAt(0).toUpperCase() + effort.slice(1);
}

/** L'enseigne et la ligne d'état du REPL (`ui::banner` de la CLI). */
const MARK_PX = markPixels();
const WORD_PX = wordPixels();

/** Une grille de pixels en SVG : des pixels nets, sans les joints des demi-blocs dans une page. */
function PixelArt({ w, h, px, className }: { w: number; h: number; px: Pixel[]; className: string }) {
  return (
    <svg className={className} viewBox={`0 0 ${w} ${h}`} preserveAspectRatio="none" shapeRendering="crispEdges" aria-hidden="true">
      {px.map((p) => (
        <rect key={`${p.x}-${p.y}`} x={p.x} y={p.y} width={1.02} height={1.02} fill={p.fill} />
      ))}
    </svg>
  );
}

function Banner({ model, session, version, profile, approvalMode, reasoningEffort, cwd, workspace }: {
  model: string;
  session: string | null;
  version: string;
  profile?: string;
  approvalMode?: string;
  reasoningEffort?: string;
  cwd?: string;
  workspace?: string;
}) {
  return (
    <div className="t-banner">
      <div className="t-logo">
        <PixelArt className="t-mark" w={MARK[0].length} h={MARK.length} px={MARK_PX} />
        <div className="t-word-col">
          <PixelArt className="t-word" w={WORD[0]!.length} h={WORD.length} px={WORD_PX} />
          <span className="t-dim">{tr("rust agent {0} {1}", G.sep, version ? `v${version}` : "web")}</span>
        </div>
      </div>
      <div className="t-banner-state">
        <span className="t-accent">{G.head}</span> <b>{model || "—"}</b> <span className="t-dim">{G.sep}</span>{" "}
        <span className="t-dim">{session ? `session ${session}` : tr("pas de session (créée au premier message)")}</span>
      </div>
      <div className="t-banner-status">
        <span>{tr("Agent:")}{" "}<b>{profile || "default"}</b></span> {G.sep}{" "}
        <span>{tr("Workspace:")}{" "}<b>{workspace || (cwd ? cwd.split("/").pop() || cwd : "—")}</b></span> {G.sep}{" "}
        <span>{tr("Effort:")}{" "}<b>{effortLabel(reasoningEffort)}</b></span> {G.sep}{" "}
        <span>{tr("Mode:")}{" "}<b>{approvalLabel(approvalMode)}</b></span>
      </div>
      <div>
        <span className="t-dim">{tr("Écrivez votre demande, ou tapez")}</span> <span className="t-hot">{tr("/help")}</span>
        <span className="t-dim"> {G.sep}{" "}{tr("Ctrl-C interrompt · Ctrl-L efface")}</span>
      </div>
    </div>
  );
}

/** La carte d'approbation, comme dans le terminal : rail jaune, commande entière dessous. */
function ApprovalCardText({ lines }: { lines: string[] }) {
  const head = lines[0];
  const foot = lines[lines.length - 1];
  const rest = lines.slice(1, -1);
  return (
    <div className="t-card">
      <div className="t-warn">{head}</div>
      {rest.map((l, i) => (
        <div key={i} className="t-rail">
          <span className="t-warn">│ </span>
          {l}
        </div>
      ))}
      <div className="t-warn">{foot}</div>
    </div>
  );
}

function Line({ item }: { item: Item }) {
  switch (item.kind) {
    case "user":
      return (
        <div className="t-user">
          <span className="t-prompt">{G.prompt} </span>
          {item.text}
        </div>
      );
    case "assistant":
      return (
        <div className="t-assistant">
          {item.text}
          {item.streaming && <span className="caret" aria-hidden />}
          {item.interrupted && <span className="t-dim">{" "}{tr("[interrompu]")}</span>}
        </div>
      );
    case "tool": {
      const err = item.status === "error";
      const done = item.status !== "running";
      const out = err ? resultText(item.result).split("\n").slice(0, 4).join("\n") : "";
      return (
        <div className="t-tool">
          <div>
            <span className="t-accent">{G.tool}</span> <b>{item.name}</b>
            {item.context ? <span className="t-dim"> {item.context}</span> : null}
          </div>
          {done && (
            <div>
              {"  "}
              <span className={err ? "t-error" : "t-ok"}>{err ? G.fail : G.ok}</span> {item.name}
              <span className="t-dim">{item.durationS != null ? ` (${decimal(item.durationS)}s)` : ""}</span>
              {out && <span className="t-dim">{`: ${out.replace(/\s+/g, " ")}`}</span>}
            </div>
          )}
        </div>
      );
    }
    case "note":
      if (item.cols) {
        return (
          <div>
            {item.text && <div className="t-accent">{item.text}</div>}
            {item.cols.map(([a, b], i) => (
              <div key={i}>
                {"  "}
                <span className="t-hot">{a}</span> <span className="t-dim">{b}</span>
              </div>
            ))}
          </div>
        );
      }
      return <div className={`t-note-${item.level}`}>{item.text}</div>;
  }
}

export function Terminal() {
  const conv = useConv();
  const st = useConvState();
  const router = useRouter();
  const [draft, setDraft] = useState("");
  const [hidden, setHidden] = useState(0); // /clear : les éléments d'id < hidden ne sont plus montrés
  const [clarifyIdx, setClarifyIdx] = useState(0);
  const [clarifyAcc, setClarifyAcc] = useState<Record<string, string>>({});
  const history = useRef<string[]>([]);
  const cursor = useRef(-1);
  const listed = useRef<SessionRow[]>([]);
  const input = useRef<HTMLTextAreaElement>(null);
  const end = useRef<HTMLDivElement>(null);

  const card = st.cards[0];
  const visible = useMemo(() => st.items.filter((i) => i.id >= hidden), [st.items, hidden]);

  // On suit la sortie tant qu'on est en bas ; remonté pour relire, on n'y est pas ramené de force.
  const out = useRef<HTMLDivElement>(null);
  const stick = useRef(true);
  useEffect(() => {
    if (stick.current) end.current?.scrollIntoView({ block: "end" });
  }, [st.items, st.cards, st.status, hidden]);

  useEffect(() => {
    input.current?.focus();
  }, [card?.id]);

  const say = (lines: string | string[], level: NoteLevel = "info") =>
    conv.note(Array.isArray(lines) ? lines.join("\n") : lines, level);
  const [version, setVersion] = useState("");
  useEffect(() => {
    apiJson<{ version?: string }>("/api/health")
      .then((h) => setVersion(h.version ?? ""))
      .catch(() => undefined);
  }, []);
  const fail = (e: unknown) => say(e instanceof Error ? e.message : String(e), "error");

  async function command(name: string, args: string): Promise<void> {
    switch (name) {
      case "help":
        conv.note(tr("Commandes"), "info", COMMANDS);
        return;
      case "new": {
        const profileArg = args.trim();
        conv.reset();
        if (profileArg) {
          await conv.create(profileArg);
          say(tr("{0} nouvelle session (agent: {1})", G.ok, profileArg), "ok");
        } else {
          say(tr("{0} nouvelle session (créée au premier message)", G.ok), "ok");
        }
        return;
      }
      case "clear":
        setHidden(st.nextId);
        return;
      case "quit":
        router.push("/");
        return;
      case "sessions": {
        const n = Math.min(100, Math.max(1, Number.parseInt(args, 10) || 20));
        const rows = (await listSessions({ limit: n })).slice(0, n);
        listed.current = rows;
        if (!rows.length) return say(tr("Aucune session."));
        for (const [i, r] of rows.entries()) {
          const cur = r.id === st.storedId;
          say(
            tr("{0} {1}  {2}  {3}  ({4} msg, {5})", cur ? G.head : " ", String(i + 1).padStart(2), r.id, sessionLabel(r), r.message_count, ago(r.last_active)),
            cur ? "accent" : "info",
          );
        }
        return;
      }
      case "resume": {
        if (!args) return say(tr("Usage : /resume <numéro de /sessions | id | début d'id>"), "error");
        const byNumber = /^\d+$/.test(args) ? listed.current[Number(args) - 1] : undefined;
        let id = byNumber?.id ?? null;
        let label = byNumber ? sessionLabel(byNumber) : "";
        if (!id) {
          const rows = listed.current.length ? listed.current : await listSessions({ limit: 200 });
          id = matchSessionId(rows.map((r) => r.id), args);
          label = rows.find((r) => r.id === id)?.title ?? "";
        }
        if (!id) return say(tr("Aucune session unique ne correspond (voir /sessions)."), "error");
        await conv.resume(id, label);
        return;
      }
      case "history": {
        const n = Math.max(1, Number.parseInt(args, 10) || 10);
        const msgs = st.items.filter((i) => i.kind === "user" || i.kind === "assistant").slice(-n);
        if (!msgs.length) return say(tr("Historique vide."));
        for (const m of msgs) {
          if (m.kind === "user") say(`user> ${m.text.slice(0, 300)}`, "accent");
          else if (m.kind === "assistant") say(`assistant> ${m.text.slice(0, 300)}`, "warn");
        }
        return;
      }
      case "title": {
        if (!args) return say(st.title ? tr("Titre : {0}", st.title) : tr("Pas de titre. Usage : /title <texte>"));
        await conv.rename(args);
        say(tr("{0} titre : {1}", G.ok, args), "ok");
        return;
      }
      case "yolo": {
        const next = !st.yolo;
        await conv.setYolo(next);
        say(
          next ? tr("yolo activé : plus de carte pour les commandes (le plancher de sécurité reste actif).") : tr("{0} yolo désactivé", G.ok),
          next ? "warn" : "ok",
        );
        return;
      }
      case "usage":
        say(usageLines(st));
        return;
      case "model": {
        if (args) {
          say(`${G.ok} model: ${await conv.setModel(args)}`, "ok");
          return;
        }
        const r = await conv.call<{
          model?: string;
          provider?: string;
          providers?: Array<{ slug: string; name?: string; models?: string[] }>;
        }>("model.options", { explicit_only: true });
        say(`model: ${r.model ?? (st.model || "?")}${r.provider ? ` (${r.provider})` : ""}`, "accent");
        for (const p of r.providers ?? []) {
          const models = (p.models ?? []).slice(0, 12);
          if (models.length) say(`  ${p.name ?? p.slug} : ${models.join(", ")}`);
        }
        say(tr("Changer : /model <nom>"));
        return;
      }
      case "skills": {
        const r = await conv.call<{ pairs?: Array<[string, string]> }>("commands.catalog", {});
        const pairs = r.pairs ?? [];
        if (pairs.length) conv.note("", "info", pairs);
        else say(tr("Aucun skill activé."));
        return;
      }
    }
  }

  async function submit(raw: string): Promise<void> {
    // Une carte en attente reçoit la réponse (comme à l'invite du terminal).
    if (card?.kind === "approval") {
      conv.note(`> ${raw}`);
      await conv.approve(card, approvalChoice(card, raw));
      return;
    }
    if (card?.kind === "plan") {
      // Comme à l'invite du terminal : « o » accepte, « n » refuse, tout autre texte refuse avec ce commentaire.
      conv.note(`> ${raw}`);
      const w = raw.trim().toLowerCase();
      const yes = ["o", "oui", "y", "yes", "accept", "accepter"].includes(w);
      const no = ["n", "non", "no", "reject", "refuser", ""].includes(w);
      await conv.answerPlan(card, yes ? { decision: "accept" } : no ? { decision: "reject" } : { decision: "reject", comment: raw.trim() });
      return;
    }
    if (card?.kind === "clarify") {
      conv.note(`> ${raw}`);
      const q = card.questions[clarifyIdx];
      if (!q) return;
      const acc = { ...clarifyAcc, [q.qid]: clarifyAnswer(card, clarifyIdx, raw) };
      if (clarifyIdx + 1 < card.questions.length) {
        setClarifyAcc(acc);
        setClarifyIdx(clarifyIdx + 1);
      } else {
        setClarifyAcc({});
        setClarifyIdx(0);
        await conv.answer(card, acc);
      }
      return;
    }
    const p = parseInput(raw);
    if (p.kind === "empty") return;
    history.current.push(raw.trim());
    cursor.current = -1;
    if (p.kind === "command" && NATIVE.has(p.name)) {
      conv.note(`${G.prompt} ${raw.trim()}`, "info");
      try {
        await command(p.name, p.args);
      } catch (e) {
        fail(e);
      }
      return;
    }
    if (st.running) {
      // Un tour à la fois : le texte revient à l'invite au lieu de partir pour être refusé.
      setDraft(raw);
      say(tr("Un tour est en cours : attendez sa fin, ou Ctrl-C pour l'interrompre. Votre texte est gardé."), "warn");
      return;
    }
    if (p.kind === "command" && !p.args) {
      // Un « /mot » qui n'est ni une commande ni un skill est une faute de frappe : il ne lance pas un tour.
      const r = await conv.call<{ pairs?: Array<[string, string]> }>("commands.catalog", {}).catch(() => null);
      if (r && !(r.pairs ?? []).some(([n]) => n.replace(/^\//, "") === p.name)) {
        say(tr("Commande inconnue : /{0}. Tapez /help pour la liste.", p.name), "error");
        return;
      }
    }
    if (!(await conv.send(p.kind === "message" ? p.text : raw.trim()))) setDraft((d) => d || raw);
  }

  function onKey(e: React.KeyboardEvent<HTMLTextAreaElement>) {
    if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
      e.preventDefault();
      const raw = draft;
      setDraft("");
      stick.current = true;
      void submit(raw).catch((x: unknown) => {
        setDraft((d) => d || raw);
        fail(x);
      });
    } else if (e.ctrlKey && e.key.toLowerCase() === "c" && !window.getSelection()?.toString()) {
      e.preventDefault();
      if (st.running) void conv.interrupt();
      else setDraft("");
    } else if (e.ctrlKey && e.key.toLowerCase() === "l") {
      e.preventDefault();
      setHidden(st.nextId);
    } else if (e.key === "ArrowUp" && !draft.includes("\n")) {
      const h = history.current;
      if (!h.length) return;
      e.preventDefault();
      cursor.current = cursor.current < 0 ? h.length - 1 : Math.max(0, cursor.current - 1);
      setDraft(h[cursor.current] ?? "");
    } else if (e.key === "ArrowDown" && cursor.current >= 0) {
      e.preventDefault();
      const h = history.current;
      cursor.current += 1;
      if (cursor.current >= h.length) {
        cursor.current = -1;
        setDraft("");
      } else setDraft(h[cursor.current] ?? "");
    } else if (e.key === "Tab" && draft.startsWith("/") && !draft.includes(" ")) {
      e.preventDefault();
      const hits = COMMANDS.map(([c]) => c.split(" ")[0] ?? "").filter((c) => c.startsWith(draft.toLowerCase()));
      if (hits.length === 1) setDraft(`${hits[0]} `);
    }
  }

  const promptLines = card
    ? card.kind === "approval"
      ? approvalPrompt(card)
      : card.kind === "plan"
      ? [tr("Valider ce plan ? (o)ui, (n)on, ou un commentaire pour le refuser")]
      : clarifyPrompt(card, clarifyIdx)
    : [];

  return (
    <div className="term" onClick={() => !window.getSelection()?.toString() && input.current?.focus()}>
      <div
        className="term-out"
        role="log"
        aria-live="polite"
        ref={out}
        onScroll={() => {
          const e = out.current;
          if (e) stick.current = e.scrollHeight - e.scrollTop - e.clientHeight < 60;
        }}
      >
        <Banner
          model={st.model}
          session={st.storedId}
          version={version}
          profile={st.profile}
          approvalMode={st.approvalMode}
          reasoningEffort={st.reasoningEffort}
          cwd={st.cwd}
          workspace={st.workspaceName}
        />
        {visible.map((it) => (
          <Line key={it.id} item={it} />
        ))}
        {card?.kind === "approval" && (
          <>
            <ApprovalCardText
              lines={(() => {
                const c = cardLines(tr("Approbation requise"), [
                  ...(card.description ? [card.description] : []),
                  ...card.command.split("\n").slice(0, 12).map((l) => `$ ${l}`),
                ]);
                return [c.head, ...c.rail, c.foot];
              })()}
            />
            <div className="t-hot">{promptLines.at(-1)}</div>
          </>
        )}
        {card?.kind === "plan" && (
          <>
            <div className="t-dim">{tr("Plan à valider (")}{card.steps.length}{" "}{tr("étape")}{card.steps.length > 1 ? "s" : ""}) :</div>
            {card.steps.map((st2) => (
              <div key={st2.id}>{`${st2.parent ? "    " : "  "}${st2.status === "completed" ? "✓" : st2.status === "in_progress" ? "▸" : "○"} ${st2.content}`}</div>
            ))}
            <div className="t-hot">{promptLines.at(-1)}</div>
          </>
        )}
        {card?.kind === "clarify" &&
          promptLines.map((l, i) => (
            <div key={`p${i}`} className="t-hot">
              {l}
            </div>
          ))}
        {st.running && !card && <div className="t-dim">{st.status || "…"}</div>}
        <div className="term-in">
          <span className="t-prompt" aria-hidden>
            {card ? "> " : st.conn === "open" ? `${G.prompt} ` : "… "}
          </span>
          <textarea
            ref={input}
            className="term-input"
            rows={Math.min(8, draft.split("\n").length)}
            value={draft}
            spellCheck={false}
            autoComplete="off"
            autoCapitalize="off"
            aria-label={tr("Entrée du terminal")}
            disabled={st.conn !== "open"}
            placeholder={st.conn === "open" ? "" : (st.connDetail ?? tr("connexion au serveur…"))}
            onChange={(e) => setDraft(e.target.value)}
            onKeyDown={onKey}
          />
        </div>
        <div ref={end} />
      </div>
      <div className="term-status">
        <span className="t-accent">{G.head}</span>
        <span>{st.model || "—"}</span>
        <span>{st.storedId ? st.storedId : tr("pas de session")}</span>
        {st.yolo && <span className="t-warn">{tr("yolo")}</span>}
        {st.usage.contextPercent != null && <span>{tr("ctx")}{" "}{st.usage.contextPercent} %</span>}
        <span>{st.running ? tr("en cours (Ctrl-C : interrompre)") : tr("prêt")}</span>
      </div>
    </div>
  );
}
