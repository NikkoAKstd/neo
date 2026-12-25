// La planification d'une tâche récurrente, en champs : ce que le formulaire montre, dans les deux sens (l'écriture que
// le serveur comprend ↔ les champs). Une écriture qui n'entre dans aucun champ reste en mode « avancé », telle quelle.
// Pur, testé dans scheduleBuilder.test.ts.

export type Repeat = "minutes" | "hours" | "daily" | "weekly" | "monthly" | "once" | "webhook" | "advanced";

export type ScheduleDraft = {
  repeat: Repeat;
  /** Toutes les `n` minutes ou heures. */
  n: number;
  /** `HH:MM`. */
  time: string;
  /** Jours de la semaine, 0 = dimanche. */
  days: number[];
  /** Jour du mois. */
  monthDay: number;
  /** `YYYY-MM-DDTHH:MM`, pour une seule fois. */
  at: string;
  /** Écriture libre (cron à 5 champs, ou phrase anglaise du serveur). */
  raw: string;
};

export const emptySchedule = (): ScheduleDraft => ({ repeat: "daily", n: 30, time: "09:00", days: [1, 2, 3, 4, 5], monthDay: 1, at: "", raw: "" });

const two = (n: number) => String(n).padStart(2, "0");

/** Les jours d'un champ cron (`1-5`, `1,3,5`, `7` = dimanche) ; `null` si l'écriture est plus riche que ça. */
function daysOf(field: string): number[] | null {
  const out = new Set<number>();
  for (const part of field.split(",")) {
    const m = /^([0-7])(?:-([0-7]))?$/.exec(part);
    if (!m) return null;
    const a = Number(m[1]);
    const b = m[2] === undefined ? a : Number(m[2]);
    if (b < a) return null;
    for (let d = a; d <= b; d++) out.add(d % 7);
  }
  return [...out].sort((a, b) => a - b);
}

/** Les champs d'une planification existante. */
export function readSchedule(display: string): ScheduleDraft {
  const s = display.trim();
  const base = { ...emptySchedule(), raw: s };
  if (!s) return base;
  if (s.toLowerCase() === "webhook") return { ...base, repeat: "webhook" };
  const ev = /^(?:every\s+)?(\d+)\s*(m|min|mins|minutes?|h|hours?|d|days?)$/i.exec(s);
  if (ev) {
    const unit = ev[2]!.toLowerCase()[0]!;
    const minutes = Number(ev[1]) * (unit === "m" ? 1 : unit === "h" ? 60 : 1440);
    if (minutes >= 60 && minutes % 60 === 0) return { ...base, repeat: "hours", n: minutes / 60 };
    if (minutes >= 1) return { ...base, repeat: "minutes", n: minutes };
  }
  const once = /^(?:once at\s+)?(\d{4}-\d{2}-\d{2})[T ](\d{2}:\d{2})$/i.exec(s);
  if (once) return { ...base, repeat: "once", at: `${once[1]}T${once[2]}` };
  const f = s.split(/\s+/);
  if (f.length === 5 && /^\d{1,2}$/.test(f[0]!) && /^\d{1,2}$/.test(f[1]!) && Number(f[0]) < 60 && Number(f[1]) < 24 && f[3] === "*") {
    const time = `${two(Number(f[1]))}:${two(Number(f[0]))}`;
    if (f[2] === "*" && f[4] === "*") return { ...base, repeat: "daily", time };
    if (f[2] === "*") {
      const days = daysOf(f[4]!);
      if (days) return { ...base, repeat: "weekly", time, days };
    }
    if (f[4] === "*" && /^\d{1,2}$/.test(f[2]!) && Number(f[2]) >= 1 && Number(f[2]) <= 31) return { ...base, repeat: "monthly", time, monthDay: Number(f[2]) };
  }
  return { ...base, repeat: "advanced" };
}

/** `1,2,3,4,5` → `1-5` : l'écriture que tout le monde reconnaît. */
const dayField = (days: number[]): string => {
  const d = [...new Set(days)].sort((a, b) => a - b);
  if (d.length === 7) return "*";
  const run = d.length > 2 && d.every((x, i) => i === 0 || x === d[i - 1]! + 1);
  return run ? `${d[0]}-${d[d.length - 1]}` : d.join(",");
};

/** L'écriture à envoyer au serveur ; "" tant que les champs ne disent rien de complet. */
export function writeSchedule(d: ScheduleDraft): string {
  const t = /^(\d{2}):(\d{2})$/.exec(d.time);
  const clock = t ? `${Number(t[2])} ${Number(t[1])}` : "";
  switch (d.repeat) {
    case "minutes":
      return Number.isInteger(d.n) && d.n >= 1 ? `every ${d.n}m` : "";
    case "hours":
      return Number.isInteger(d.n) && d.n >= 1 ? `every ${d.n}h` : "";
    case "daily":
      return clock && `${clock} * * *`;
    case "weekly":
      return clock && d.days.length ? `${clock} * * ${dayField(d.days)}` : "";
    case "monthly":
      return clock && Number.isInteger(d.monthDay) && d.monthDay >= 1 && d.monthDay <= 31 ? `${clock} ${d.monthDay} * *` : "";
    case "once":
      return /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}$/.test(d.at) ? d.at : "";
    case "webhook":
      return "webhook";
    case "advanced":
      return d.raw.trim();
  }
}
