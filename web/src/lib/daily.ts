/** Une barre d'un graphique « par jour » : un jour, ou une semaine sur une longue période. */
export type Bucket<T> = { key: string; label: string; days: T[] };

const DAY = 86_400_000;
const iso = (t: number) => new Date(t).toISOString().slice(0, 10);

/**
 * Remplit les jours sans activité : le serveur ne rend que les jours où il s'est passé quelque chose, et une seule
 * barre au milieu du vide ne dit pas quand. Les jours du serveur sont en UTC. Au-delà de 92 jours, une barre par semaine.
 * Un jour hors de la période (horloges décalées) est gardé plutôt que perdu.
 */
export function buckets<T extends { day: string }>(daily: readonly T[], days: number, now = Date.now()): Bucket<T>[] {
  const today = Date.parse(iso(now));
  const known = daily.map((d) => Date.parse(d.day)).filter((t) => !Number.isNaN(t));
  const last = Math.max(today, ...known);
  const step = days > 92 ? 7 : 1;
  const count = Math.max(1, Math.ceil((last - Math.min(last - (days - 1) * DAY, ...known) + DAY) / DAY / step));
  const first = last - (count * step - 1) * DAY;
  const out: Bucket<T>[] = [];
  for (let i = 0; i < count; i++) {
    const key = iso(first + i * step * DAY);
    out.push({ key, label: `${key.slice(8)}/${key.slice(5, 7)}`, days: [] });
  }
  for (const d of daily) {
    const t = Date.parse(d.day);
    if (!Number.isNaN(t)) out[Math.floor((t - first) / DAY / step)]!.days.push(d);
  }
  return out;
}

/** Les barres qui portent une date : une sur `n`, la dernière toujours, huit au plus. */
export function ticked(i: number, count: number, max = 8): boolean {
  const n = Math.ceil(count / max);
  return (count - 1 - i) % n === 0;
}
