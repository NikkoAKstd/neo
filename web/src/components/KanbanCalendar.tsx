"use client";

import { intlLocale, tr } from "@/lib/i18n";
import { useState } from "react";
import { COLUMN_LABEL, dayKey, monthGrid, noonOf, weekOf, type Task } from "@/lib/kanban";
import { Icon } from "./Icon";

const WEEKDAYS = ["lun.", "mar.", "mer.", "jeu.", "ven.", "sam.", "dim."];
const fmtDay = (d: Date) => d.toLocaleDateString(intlLocale(), { day: "numeric", month: "short" });

/** Échéance et étiquettes d'une tâche, en petites pastilles ; une échéance dépassée (tâche pas finie) est signalée. */
export function TaskMeta({ t, now = Date.now() }: { t: Task; now?: number }) {
  const late = !!t.due && t.status !== "done" && t.status !== "archived" && dayKey(t.due) < dayKey(new Date(now));
  if (!t.due && !t.labels?.length) return null;
  return (
    <span className="task-meta">
      {t.due ? <span className={`badge${late ? " warn" : ""}`}>{late ? tr("en retard · ") : ""}{fmtDay(new Date(t.due * 1000))}</span> : null}
      {t.labels?.map((l) => (
        <span key={l} className="badge label">
          #{l}
        </span>
      ))}
    </span>
  );
}

function Day({ d, tasks, today, dim, onOpen, onDue }: { d: Date; tasks: Task[]; today: boolean; dim?: boolean; onOpen: (id: string) => void; onDue: (id: string, due: number) => void }) {
  return (
    <section
      className={`cal-day${today ? " today" : ""}${dim ? " dim" : ""}`}
      aria-label={d.toLocaleDateString(intlLocale(), { weekday: "long", day: "numeric", month: "long" })}
      onDragOver={(e) => e.preventDefault()}
      onDrop={(e) => {
        const id = e.dataTransfer.getData("text/plain");
        if (id) onDue(id, noonOf(d));
      }}
    >
      <h4>{d.getDate()}</h4>
      {tasks.map((t) => (
        <button key={t.id} className={`cal-task${t.status === "done" ? " done" : ""}`} draggable onDragStart={(e) => e.dataTransfer.setData("text/plain", t.id)} onClick={() => onOpen(t.id)} title={`${t.title} — ${COLUMN_LABEL[t.status] ?? t.status}`}>
          {t.title}
        </button>
      ))}
    </section>
  );
}

/** Vues Semaine et Calendrier : les tâches posées sur leur jour d'échéance ; glisser une tâche sur un jour change son échéance. */
export function KanbanCalendar({ tasks, view, onOpen, onDue }: { tasks: Task[]; view: "week" | "month"; onOpen: (id: string) => void; onDue: (id: string, due: number) => void }) {
  const [anchor, setAnchor] = useState(() => new Date());
  const days = view === "week" ? weekOf(anchor) : monthGrid(anchor);
  const byDay = new Map<string, Task[]>();
  for (const t of tasks) if (t.due) byDay.set(dayKey(t.due), [...(byDay.get(dayKey(t.due)) ?? []), t]);
  const todayKey = dayKey(new Date());
  const undated = tasks.filter((t) => !t.due && t.status !== "done");
  const shift = (n: number) =>
    setAnchor((a) => (view === "week" ? new Date(a.getFullYear(), a.getMonth(), a.getDate() + 7 * n) : new Date(a.getFullYear(), a.getMonth() + n, 1)));
  const title =
    view === "week"
      ? tr("Semaine du {0} au {1}", fmtDay(days[0]!), fmtDay(days[6]!))
      : anchor.toLocaleDateString(intlLocale(), { month: "long", year: "numeric" }).replace(/^./, (c) => c.toUpperCase());
  return (
    <div className="cal">
      <div className="cal-bar">
        <button className="icon-btn" aria-label={view === "week" ? tr("Semaine précédente") : tr("Mois précédent")} onClick={() => shift(-1)}>
          <Icon name="chevronRight" size={16} className="flip" />
        </button>
        <b className="cal-title">{title}</b>
        <button className="icon-btn" aria-label={view === "week" ? tr("Semaine suivante") : tr("Mois suivant")} onClick={() => shift(1)}>
          <Icon name="chevronRight" size={16} />
        </button>
        <button className="btn" onClick={() => setAnchor(new Date())}>
          {tr("Aujourd'hui")}
        </button>
        <span className="muted small">{undated.length ? tr("{0} tâche{1} sans échéance (vue Liste)", undated.length, undated.length > 1 ? "s" : "") : ""}</span>
      </div>
      <div className={`cal-grid ${view}`}>
        {WEEKDAYS.map((w) => (
          <div key={w} className="cal-head muted small">
            {w}
          </div>
        ))}
        {days.map((d) => (
          <Day key={dayKey(d)} d={d} tasks={byDay.get(dayKey(d)) ?? []} today={dayKey(d) === todayKey} dim={view === "month" && d.getMonth() !== anchor.getMonth()} onOpen={onOpen} onDue={onDue} />
        ))}
      </div>
    </div>
  );
}
