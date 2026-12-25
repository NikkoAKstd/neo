import { describe, expect, it } from "vitest";
import type { SessionRow } from "./conversation";
import { groupRows } from "./sessions";

const at = (y: number, mo: number, d: number, h: number, mi = 0) => new Date(y, mo - 1, d, h, mi).getTime() / 1000;
const row = (id: string, last_active: number, pinned = false) => ({ id, last_active, pinned }) as unknown as SessionRow;
const ids = (g: ReturnType<typeof groupRows>) => g.map((x) => x.rows.map((r) => r.id));

describe("groupRows", () => {
  const now = at(2026, 12, 18, 7, 26);

  it("une session de la veille à 9 h 26 n'est pas d'aujourd'hui à 7 h 26 (24 h glissantes ≠ jour)", () => {
    const g = groupRows([row("hier", at(2026, 12, 17, 9, 26)), row("ce-matin", at(2026, 12, 18, 7, 2))], now);
    expect(ids(g)).toEqual([["ce-matin"], ["hier"]]);
  });

  it("minuit est la limite d'aujourd'hui, et il y a sept jours celle de la semaine", () => {
    const g = groupRows([row("minuit", at(2026, 12, 18, 0, 0)), row("hier-23h59", at(2026, 12, 17, 23, 59)), row("il-y-a-7j", at(2026, 12, 11, 0, 0)), row("avant", at(2026, 12, 10, 23, 59))], now);
    expect(ids(g)).toEqual([["minuit"], ["hier-23h59", "il-y-a-7j"], ["avant"]]);
  });

  it("les épinglées passent en premier, quelle que soit leur date", () => {
    const g = groupRows([row("vieille", at(2026, 1, 1, 12), true), row("recente", at(2026, 12, 18, 7, 0))], now);
    expect(ids(g)).toEqual([["vieille"], ["recente"]]);
  });
});
