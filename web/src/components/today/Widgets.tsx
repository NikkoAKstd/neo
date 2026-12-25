"use client";

import { askConfirm } from "../Dialogs";
import { TAB_GONE_EVENT } from "@/lib/sessionTabs";
import { tr } from "@/lib/i18n";
import Link from "next/link";
import { useRouter } from "next/navigation";
import { useEffect, useMemo, useState, type ComponentType } from "react";
import { useLoad } from "../settings/common";
import { Icon, type IconName } from "../Icon";
import { PlanMeter, PlanList } from "../PlanView";
import { Check, ChipSet, Row, Seg } from "./primitives";
import { listJobs } from "@/lib/cron";
import { COLUMNS, COLUMN_LABEL, listBoards, loadBoard } from "@/lib/kanban";
import { buckets } from "@/lib/daily";
import { DayBars } from "../DayBars";
import { METRIC_LABEL, VIEW_LABEL, buildSeries, formatValue, modelNames, supportsDays, type Metric, type View } from "@/lib/metrics";
import { planOf, progress } from "@/lib/plan";
import { SPEND_VIEW_LABEL, budgetShare, cost, formatUsd, spendLines, type SpendView } from "@/lib/spend";
import { ago, deleteSession, listSessions, sessionLabel } from "@/lib/sessions";
import { Menu } from "../Menu";
import { feedActions, feedIsProblem, feedTitle, listFeed, type FeedAction, type FeedEntry, markFeedSeen, mib, stats, usage } from "@/lib/settings";
import { errorText } from "@/lib/rpc";
import { whenLabel } from "@/lib/today";
import { DRAFT_EVENT, draftKey, getDraft, setDraft } from "@/lib/drafts";
import { useConv, useConvState } from "@/lib/useConversation";
import type { Config, WidgetType } from "@/lib/widgets";

type BodyProps = { cfg: Config; now: Date };
type SetProps = { cfg: Config; set: (p: Config) => void };
export type Def = { icon: IconName; to?: string; Body: ComponentType<BodyProps>; Settings?: ComponentType<SetProps>; Quick?: ComponentType<SetProps> };

/** Un tableau de bord reste ouvert des heures : ses chiffres se relisent chaque minute, et au retour sur l'onglet. */
function usePoll(reload: () => void, ms = 60_000) {
  useEffect(() => {
    const go = () => void (document.hidden || reload());
    const t = setInterval(go, ms);
    document.addEventListener("visibilitychange", go);
    return () => {
      clearInterval(t);
      document.removeEventListener("visibilitychange", go);
    };
  }, [reload, ms]);
}

const FEED_STATUS: Record<string, string> = { failed: tr("échec"), error: tr("erreur"), timeout: tr("délai dépassé"), ok: tr("réussi"), success: tr("réussi"), succeeded: tr("réussi"), completed: tr("terminé"), blocked: tr("bloqué"), done: tr("terminé") };

const str = (c: Config, k: string) => (typeof c[k] === "string" ? (c[k] as string) : "");
const flag = (c: Config, k: string) => c[k] === true;
const list = (c: Config, k: string) => (Array.isArray(c[k]) ? (c[k] as string[]) : []);
const num = (c: Config, k: string) => Number(str(c, k)) || 0;

const Loading = () => <div className="muted">…</div>;
const Unavailable = ({ what }: { what: string }) => <div className="muted small">{what}{" "}{tr("indisponible.")}</div>;

// ---- Maintenant
function NowBody() {
  const st = useConvState();
  const sys = useLoad(stats);
  useEffect(() => {
    const t = setInterval(() => !document.hidden && sys.reload(), 5000);
    return () => clearInterval(t);
  }, [sys.reload]);
  const waiting = st.cards.length > 0;
  return (
    <>
      <ul className="today-lines">
        {waiting && (
          <li className="attn">
            <span>{tr("Une demande attend votre réponse")}{st.title ? tr(" dans « {0} »", st.title) : ""}.</span>
            <Link href="/" className="btn primary">
              {tr("Répondre")}
            </Link>
          </li>
        )}
        <li>
          <span>{sys.data ? (sys.data.running_turns > 0 ? tr("{0} tour{1} en cours sur le serveur", sys.data.running_turns, sys.data.running_turns > 1 ? "s" : "") : tr("Aucun tour en cours")) : "…"}</span>
        </li>
        {st.running && (
          <li>
            <span>{tr("Cette fenêtre suit «")}{" "}{st.title || tr("une conversation")}{" "}{tr("» : un tour est en cours.")}</span>
            <Link href="/" className="link-btn">
              {tr("Voir")}
            </Link>
          </li>
        )}
        {sys.data && (
          <li className="muted">
            <span>
              {sys.data.connections}{" "}{tr("connexion")}{sys.data.connections > 1 ? "s" : ""} · {sys.data.mcp_live}{" "}{tr("serveur")}{sys.data.mcp_live > 1 ? "s" : ""}{" "}{tr("MCP actif")}{sys.data.mcp_live > 1 ? "s" : ""}
            </span>
          </li>
        )}
      </ul>
      {sys.err && <Unavailable what={tr("Statut du serveur")} />}
    </>
  );
}

// ---- Plan
function PlanBody() {
  const st = useConvState();
  const steps = useMemo(() => planOf(st.items).current, [st.items]);
  const p = progress(steps);
  if (steps.length === 0) return <div className="muted">{tr("Aucun plan dans la conversation ouverte.")}</div>;
  return (
    <>
      <div className="today-plan-head">
        <span>
          {p.finished ? tr("Plan terminé") : `${p.done}/${p.total}`}
          {!p.finished && p.active ? ` · ${p.active.status === "in_progress" ? tr("en cours") : tr("ensuite")} : ${p.active.content}` : ""}
        </span>
        <PlanMeter steps={steps} />
      </div>
      <PlanList steps={steps} />
      <Link href="/" className="link-btn">
        {tr("Voir dans «")}{" "}{st.title || tr("la conversation")} »
      </Link>
    </>
  );
}

// ---- À venir
function UpcomingBody({ cfg, now }: BodyProps) {
  const jobs = useLoad(listJobs);
  usePoll(jobs.reload);
  const limit = num(cfg, "limit") || 5;
  const next = useMemo(
    () =>
      (jobs.data ?? [])
        .filter((j) => j.enabled && j.next_run_at && !(flag(cfg, "hidePaused") && j.state === "paused"))
        .sort((a, b) => new Date(a.next_run_at ?? 0).getTime() - new Date(b.next_run_at ?? 0).getTime())
        .slice(0, limit),
    [jobs.data, cfg, limit],
  );
  if (jobs.err) return <Unavailable what={tr("Tâches planifiées")} />;
  if (!jobs.data) return <Loading />;
  if (next.length === 0) return <div className="muted">{tr("Aucune tâche planifiée à venir.")}</div>;
  return (
    <ul className="today-lines">
      {next.map((j) => (
        <li key={j.id}>
          <span className="today-name">{j.name}</span>
          <span className="muted today-when">{j.live_execution ? tr("en cours") : (whenLabel(j.next_run_at, now) ?? "—")}</span>
        </li>
      ))}
    </ul>
  );
}
function UpcomingSettings({ cfg, set }: SetProps) {
  return (
    <>
      <Row label={tr("Combien")}>
        <Seg label={tr("Nombre de tâches")} value={str(cfg, "limit")} options={["3", "5", "10"].map((v) => ({ value: v, label: v }))} onChange={(v) => set({ limit: v })} size="sm" />
      </Row>
      <Check label={tr("Masquer les tâches en pause")} checked={flag(cfg, "hidePaused")} onChange={(v) => set({ hidePaused: v })} />
    </>
  );
}

// ---- Tâches (Kanban)
function useBoard(board: string) {
  return useLoad(async () => loadBoard(board || (await listBoards()).current), [board]);
}
function TasksBody({ cfg }: BodyProps) {
  const board = useBoard(str(cfg, "board"));
  usePoll(board.reload);
  const cols = list(cfg, "columns");
  if (board.err) return <Unavailable what={tr("Kanban")} />;
  if (!board.data) return <Loading />;
  const columns = board.data.columns;
  const count = (n: string) => columns.find((c) => c.name === n)?.tasks.length ?? 0;
  const blocked = flag(cfg, "showBlocked") ? (columns.find((c) => c.name === "blocked")?.tasks.slice(0, 3) ?? []) : [];
  return (
    <>
      {cols.length === 0 ? (
        <div className="muted small">{tr("Aucune colonne choisie (réglages).")}</div>
      ) : (
        <ul className="today-counts">
          {cols.map((c) => (
            <li key={c} className={c === "blocked" && count(c) > 0 ? "warn" : ""}>
              <b>{count(c)}</b>
              <span>{(COLUMN_LABEL[c] ?? c).toLowerCase()}</span>
            </li>
          ))}
        </ul>
      )}
      {blocked.length > 0 && (
        <ul className="today-lines">
          {blocked.map((t) => (
            <li key={t.id}>
              <Link href={`/kanban/?id=${encodeURIComponent(t.id)}${str(cfg, "board") ? `&board=${encodeURIComponent(str(cfg, "board"))}` : ""}`} className="today-name">{t.title}</Link>
              <span className="muted">{t.assignee ?? ""}</span>
            </li>
          ))}
        </ul>
      )}
    </>
  );
}
function TasksSettings({ cfg, set }: SetProps) {
  const boards = useLoad(listBoards);
  return (
    <>
      <Row label={tr("Tableau")}>
        <select className="input narrow" aria-label={tr("Tableau Kanban")} value={str(cfg, "board")} onChange={(e) => set({ board: e.target.value })}>
          <option value="">{tr("Tableau courant")}</option>
          {(boards.data?.boards ?? []).map((b) => (
            <option key={b.slug} value={b.slug}>
              {b.name}
            </option>
          ))}
        </select>
      </Row>
      <Row label={tr("Colonnes comptées")}>
        <ChipSet label={tr("Colonnes")} options={COLUMNS.map((c) => ({ value: c, label: COLUMN_LABEL[c] ?? c }))} value={list(cfg, "columns")} onChange={(v) => set({ columns: v })} />
      </Row>
      <Check label={tr("Lister les tâches bloquées")} checked={flag(cfg, "showBlocked")} onChange={(v) => set({ showBlocked: v })} />
    </>
  );
}

// ---- Métriques
function MetricsBody({ cfg }: BodyProps) {
  const days = num(cfg, "period") || 7;
  const u = useLoad(() => usage(days), [days]);
  const metric = (str(cfg, "metric") || "tokens") as Metric;
  if (u.err) return <Unavailable what={tr("Usage")} />;
  if (!u.data) return <Loading />;
  const s = buildSeries(u.data, { metric, view: (str(cfg, "view") || "days") as View, models: list(cfg, "models") });
  const periodLabel = days === 1 ? tr("aujourd'hui") : tr("{0} jours", days);
  return (
    <>
      <div className="today-usage">
        <span>
          {tr("{0} · {1} :", METRIC_LABEL[metric], periodLabel)} <b>{formatValue(metric, s.total)}</b>
          {metric !== "cost" ? ` ${s.unit}` : ""}
        </span>
        {s.coerced && <span className="muted small">{tr("Par modèle (pas de détail par jour)")}</span>}
      </div>
      {s.rows.length === 0 || s.total === 0 ? (
        <div className="muted small">{tr("Aucune activité sur la période")}{list(cfg, "models").length ? tr(" pour ces modèles") : ""}.</div>
      ) : s.view === "days" ? (
        <DayBars
          small
          label={tr("{0} par jour", METRIC_LABEL[metric])}
          bars={buckets(s.rows.map((r) => ({ ...r, day: r.key })), days).map((b) => {
            const sum = (f: (r: (typeof s.rows)[number]) => number) => b.days.reduce((n, r) => n + f(r), 0);
            const split = metric === "tokens";
            const [value, out] = [sum((r) => (split ? (r.input ?? 0) : r.value)), split ? sum((r) => r.output ?? 0) : 0];
            return { key: b.key, label: b.label, value, out, title: `${b.label} : ${formatValue(metric, value + out)}${split ? tr(" ({0} en entrée, {1} en sortie)", formatValue(metric, value), formatValue(metric, out)) : ""}` };
          })}
        />
      ) : (
        <ul className="mrows">
          {s.rows.map((r) => (
            <li key={r.key} title={r.label}>
              <span className="mrow-name">{r.label}</span>
              <span className="mrow-track">
                <span style={{ transform: `scaleX(${r.value / s.max})` }} />
              </span>
              <span className="mrow-val">{formatValue(metric, r.value)}</span>
            </li>
          ))}
        </ul>
      )}
    </>
  );
}
function MetricsQuick({ cfg, set }: SetProps) {
  return <Seg label={tr("Période")} size="sm" value={str(cfg, "period")} options={[{ value: "1", label: tr("{0} j", 1) }, { value: "7", label: tr("{0} j", 7) }, { value: "30", label: tr("{0} j", 30) }, { value: "90", label: tr("{0} j", 90) }]} onChange={(v) => set({ period: v })} />;
}
function MetricsSettings({ cfg, set }: SetProps) {
  const days = num(cfg, "period") || 7;
  const u = useLoad(() => usage(days), [days]);
  const metric = (str(cfg, "metric") || "tokens") as Metric;
  const byDay = supportsDays(metric);
  const showModels = str(cfg, "view") === "models" || !byDay;
  return (
    <>
      <Row label={tr("Mesure")}>
        <Seg label={tr("Mesure")} size="sm" value={metric} options={(Object.keys(METRIC_LABEL) as Metric[]).map((m) => ({ value: m, label: METRIC_LABEL[m] }))} onChange={(v) => set({ metric: v })} />
      </Row>
      <Row label={tr("Vue")}>
        <Seg label={tr("Vue")} size="sm" value={byDay ? ((str(cfg, "view") || "days") as View) : "models"} options={(Object.keys(VIEW_LABEL) as View[]).map((v) => ({ value: v, label: VIEW_LABEL[v], disabled: v === "days" && !byDay }))} onChange={(v) => set({ view: v })} />
      </Row>
      {showModels && (
        <Row label={tr("Modèles")}>
          <ChipSet label={tr("Filtrer par modèle")} options={(u.data ? modelNames(u.data) : []).map((m) => ({ value: m, label: m }))} value={list(cfg, "models")} onChange={(v) => set({ models: v })} empty={tr("Aucun modèle utilisé sur la période.")} />
        </Row>
      )}
    </>
  );
}

// ---- Reprendre
function RecentBody({ cfg }: BodyProps) {
  const router = useRouter();
  const conv = useConv();
  const st = useConvState();
  const rows = useLoad(() => listSessions({ limit: 60 }));
  usePoll(rows.reload);
  const [err, setErr] = useState("");
  const q = str(cfg, "query").trim().toLowerCase();
  const shown = useMemo(
    () =>
      (rows.data ?? [])
        .filter((r) => (!flag(cfg, "pinnedOnly") || r.pinned) && (!q || sessionLabel(r).toLowerCase().includes(q) || r.preview.toLowerCase().includes(q)))
        .slice(0, num(cfg, "limit") || 6),
    [rows.data, cfg, q],
  );
  if (rows.err) return <Unavailable what={tr("Conversations")} />;
  if (!rows.data) return <Loading />;
  if (shown.length === 0) return <div className="muted">{flag(cfg, "pinnedOnly") || q ? tr("Aucune conversation ne correspond au filtre.") : tr("Aucune conversation pour l'instant.")}</div>;
  return (
    <>
    {err && <p className="error small" role="alert">{err}</p>}
    <ul className="today-lines">
      {shown.map((r) => (
        <li key={r.id}>
          <button
            type="button"
            className="today-go"
            onClick={() => {
              router.push("/");
              void conv.resume(r.id, sessionLabel(r)).catch(() => undefined);
            }}
          >
            <span className="today-name">{sessionLabel(r)}</span>
            <span className="muted today-when">{ago(r.last_active)}</span>
          </button>
          <Menu
            label={tr("Actions pour {0}", sessionLabel(r))}
            items={[
              {
                label: tr("Supprimer"),
                icon: "trash",
                danger: true,
                onSelect: async () => {
                  if (!(await askConfirm({ title: tr("Supprimer « {0} » ?", sessionLabel(r)), help: tr("La conversation et ses messages sont effacés définitivement. Pour la garder sans la voir dans la liste, archivez-la."), ok: tr("Supprimer"), danger: true }))) return;
                  try {
                    await deleteSession(r.id);
                  } catch (e) {
                    setErr(tr("« {0} » n'a pas été supprimée : {1}", sessionLabel(r), errorText(e)));
                    return;
                  }
                  setErr("");
                  window.dispatchEvent(new CustomEvent(TAB_GONE_EVENT, { detail: r.id }));
                  if (r.id === conv.getState().storedId) conv.startDraft();
                  rows.reload();
                },
              },
            ]}
          />
        </li>
      ))}
    </ul>
    </>
  );
}
function RecentSettings({ cfg, set }: SetProps) {
  return (
    <>
      <Row label={tr("Combien")}>
        <Seg label={tr("Nombre de conversations")} value={str(cfg, "limit")} options={["3", "6", "10"].map((v) => ({ value: v, label: v }))} onChange={(v) => set({ limit: v })} size="sm" />
      </Row>
      <Row label={tr("Contient")}>
        <input className="input narrow" aria-label={tr("Filtrer par texte")} placeholder={tr("Mot du titre…")} value={str(cfg, "query")} onChange={(e) => set({ query: e.target.value })} />
      </Row>
      <Check label={tr("Seulement les épinglées")} checked={flag(cfg, "pinnedOnly")} onChange={(v) => set({ pinnedOnly: v })} />
    </>
  );
}

// ---- Serveur
function ServerBody({ cfg }: BodyProps) {
  const sys = useLoad(stats);
  useEffect(() => {
    const t = setInterval(() => !document.hidden && sys.reload(), 5000);
    return () => clearInterval(t);
  }, [sys.reload]);
  if (sys.err) return <Unavailable what={tr("Statut du serveur")} />;
  if (!sys.data) return <Loading />;
  const d = sys.data;
  const lines: Array<[string, string]> = [];
  if (flag(cfg, "memory")) lines.push([tr("Mémoire"), mib(d.rss_bytes)]);
  if (flag(cfg, "db")) lines.push([tr("Base de données"), mib(d.db_bytes)]);
  if (flag(cfg, "connections")) lines.push([tr("Connexions"), String(d.connections)]);
  if (flag(cfg, "fds")) lines.push([tr("Descripteurs ouverts"), String(d.open_fds)]);
  if (lines.length === 0) return <div className="muted small">{tr("Rien à afficher (réglages).")}</div>;
  return (
    <dl className="today-dl">
      {lines.map(([k, v]) => (
        <div key={k}>
          <dt>{k}</dt>
          <dd>{v}</dd>
        </div>
      ))}
    </dl>
  );
}
function ServerSettings({ cfg, set }: SetProps) {
  return (
    <>
      <Check label={tr("Mémoire")} checked={flag(cfg, "memory")} onChange={(v) => set({ memory: v })} />
      <Check label={tr("Base de données")} checked={flag(cfg, "db")} onChange={(v) => set({ db: v })} />
      <Check label={tr("Connexions")} checked={flag(cfg, "connections")} onChange={(v) => set({ connections: v })} />
      <Check label={tr("Descripteurs ouverts")} checked={flag(cfg, "fds")} onChange={(v) => set({ fds: v })} />
    </>
  );
}

// ---- Journal
function FeedBody({ cfg }: BodyProps) {
  const router = useRouter();
  const conv = useConv();
  const [done, setDone] = useState<Record<number, string>>({});
  const run = (e: FeedEntry, a: FeedAction) =>
    void a.run(conv, router).then(
      () => setDone((d) => ({ ...d, [e.id]: a.done ?? "" })),
      () => setDone((d) => ({ ...d, [e.id]: tr("échec") })),
    );
  /** Ouvre une nouvelle conversation dont le brouillon cite l'événement (rien n'est envoyé tant qu'on n'a pas validé). */
  const askAgent = (title: string) => {
    const ask = tr("Que s'est-il passé ? {0}. Regarde les journaux et dis-moi quoi faire.", title);
    // Un brouillon déjà commencé n'est pas écrasé : la question s'y ajoute.
    const before = getDraft(localStorage, draftKey(null)).trim();
    setDraft(localStorage, draftKey(null), before && !before.includes(ask) ? `${before}\n\n${ask}` : ask);
    window.dispatchEvent(new Event(DRAFT_EVENT));
    router.push("/");
  };
  const feed = useLoad(() => listFeed(60));
  useEffect(() => {
    const t = setInterval(() => !document.hidden && feed.reload(), 15000);
    return () => clearInterval(t);
  }, [feed.reload]);
  if (feed.err) return <Unavailable what={tr("Journal")} />;
  if (!feed.data) return <Loading />;
  const rows = feed.data.entries.filter((e) => !flag(cfg, "onlyProblems") || feedIsProblem(e)).slice(0, num(cfg, "limit") || 5);
  if (rows.length === 0) return <div className="muted">{flag(cfg, "onlyProblems") ? tr("Aucun problème récent.") : tr("Aucun événement pour l'instant.")}</div>;
  return (
    <>
      <ul className="today-lines">
        {rows.map((e) => (
          <li key={e.id}>
            <span className="today-go feed-row">
              <span className="today-name">{feedTitle(e)}</span>
              {!e.seen && <span className="badge">{tr("nouveau")}</span>}
              {e.status && <span className={`badge${feedIsProblem(e) ? " warn" : ""}`}>{FEED_STATUS[e.status] ?? e.status}</span>}
              {feedActions(e).map((a) =>
                a.href ? (
                  <a key={a.label} className="btn" href={a.href} target="_blank" rel="noopener noreferrer">
                    {a.label}
                  </a>
                ) : (
                  <button key={a.label} type="button" className="btn" disabled={e.id in done} onClick={() => run(e, a)}>
                    {done[e.id] ? done[e.id] : a.label}
                  </button>
                ),
              )}
              {feedIsProblem(e) && (
                <button type="button" className="btn" onClick={() => askAgent(e.title)}>
                  {tr("Demander à l'agent")}
                </button>
              )}
              <span className="muted today-when">{ago(e.ts)}</span>
            </span>
          </li>
        ))}
      </ul>
      {feed.data.unseen > 0 && (
        <button type="button" className="btn" onClick={() => void markFeedSeen().then(() => feed.reload())}>
          {tr("Tout marquer comme lu (")}{feed.data.unseen})
        </button>
      )}
    </>
  );
}
function FeedSettings({ cfg, set }: SetProps) {
  return (
    <>
      <Row label={tr("Combien")}>
        <Seg label={tr("Nombre d'événements")} value={str(cfg, "limit")} options={["5", "10", "20"].map((v) => ({ value: v, label: v }))} onChange={(v) => set({ limit: v })} size="sm" />
      </Row>
      <Check label={tr("Seulement les problèmes (échecs, blocages)")} checked={flag(cfg, "onlyProblems")} onChange={(v) => set({ onlyProblems: v })} />
    </>
  );
}

// ---- Dépenses
function SpendBody({ cfg }: BodyProps) {
  const days = num(cfg, "period") || 7;
  const c = useLoad(() => cost(days), [days]);
  const view = (str(cfg, "view") || "days") as SpendView;
  if (c.err) return <Unavailable what={tr("Dépenses")} />;
  if (!c.data) return <Loading />;
  const lines = spendLines(c.data, view);
  const max = Math.max(0.000001, ...lines.map((l) => l.usd));
  const share = budgetShare(c.data.today);
  const periodLabel = days === 1 ? tr("aujourd'hui") : tr("{0} jours", days);
  return (
    <>
      <div className="today-usage">
        <span>
          {tr("Aujourd'hui :")}{" "}<b>{formatUsd(c.data.today.usd)}</b>
          {c.data.today.budget_usd !== null ? tr(" sur {0}", formatUsd(c.data.today.budget_usd)) : ""}
        </span>
        {days > 1 && (
          <span>
            {tr("{0} :", periodLabel)} <b>{formatUsd(c.data.total_usd)}</b>
          </span>
        )}
      </div>
      {share !== null && (
        <div className="mrow-track" role="meter" aria-label={tr("Plafond du jour")} aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round(share * 100)}>
          <span style={{ transform: `scaleX(${share})` }} />
        </div>
      )}
      {lines.length === 0 || c.data.total_usd === 0 ? (
        <div className="muted small">{tr("Aucune dépense sur la période.")}</div>
      ) : view === "days" ? (
        <DayBars
          small
          label={tr("Dépenses par jour")}
          bars={buckets(lines.map((l) => ({ ...l, day: l.key })), days).map((b) => {
            const usd = b.days.reduce((n, l) => n + l.usd, 0);
            return { key: b.key, label: b.label, value: usd, title: `${b.label} : ${formatUsd(usd)}` };
          })}
        />
      ) : (
        <ul className="mrows">
          {lines.map((l) => (
            <li key={l.key} title={l.label}>
              <span className="mrow-name">{l.label}</span>
              <span className="mrow-track">
                <span style={{ transform: `scaleX(${l.usd / max})` }} />
              </span>
              <span className="mrow-val">{formatUsd(l.usd)}</span>
            </li>
          ))}
        </ul>
      )}
      {c.data.unpriced.length > 0 && <div className="muted small">{tr("Sans prix déclaré (non comptés) :")}{" "}{c.data.unpriced.join(", ")}.</div>}
    </>
  );
}
function SpendQuick({ cfg, set }: SetProps) {
  return <Seg label={tr("Période")} size="sm" value={str(cfg, "period")} options={[{ value: "1", label: tr("{0} j", 1) }, { value: "7", label: tr("{0} j", 7) }, { value: "30", label: tr("{0} j", 30) }, { value: "90", label: tr("{0} j", 90) }]} onChange={(v) => set({ period: v })} />;
}
function SpendSettings({ cfg, set }: SetProps) {
  return (
    <Row label={tr("Vue")}>
      <Seg label={tr("Vue")} size="sm" value={(str(cfg, "view") || "days") as SpendView} options={(Object.keys(SPEND_VIEW_LABEL) as SpendView[]).map((v) => ({ value: v, label: SPEND_VIEW_LABEL[v] }))} onChange={(v) => set({ view: v })} />
    </Row>
  );
}

export const WIDGETS: Record<WidgetType, Def> = {
  now: { icon: "auto", Body: NowBody },
  plan: { icon: "kanban", to: "/", Body: PlanBody },
  upcoming: { icon: "clock", to: "/cron/", Body: UpcomingBody, Settings: UpcomingSettings },
  tasks: { icon: "kanban", to: "/kanban/", Body: TasksBody, Settings: TasksSettings },
  metrics: { icon: "brain", to: "/settings/?tab=analytics", Body: MetricsBody, Settings: MetricsSettings, Quick: MetricsQuick },
  spend: { icon: "brain", to: "/settings/?tab=analytics", Body: SpendBody, Settings: SpendSettings, Quick: SpendQuick },
  recent: { icon: "chat", Body: RecentBody, Settings: RecentSettings },
  feed: { icon: "auto", Body: FeedBody, Settings: FeedSettings },
  server: { icon: "gear", to: "/settings/?tab=system", Body: ServerBody, Settings: ServerSettings },
};
