import { expect, it } from "vitest";
import { inTurn, trySummary, type LiveResult } from "./liveTries";

const r = (level: LiveResult["level"], usd: number | null): LiveResult => ({ id: level, kind: "model", level, text: "", usd });

it("fait chaque essai une fois, jamais plus que demandé à la fois", async () => {
  let now = 0;
  let most = 0;
  const seen: number[] = [];
  await inTurn([1, 2, 3, 4, 5, 6, 7], 3, async (n) => {
    most = Math.max(most, ++now);
    await new Promise((ok) => setTimeout(ok, 2));
    seen.push(n);
    now--;
  });
  expect(most).toBe(3);
  expect(seen.sort()).toEqual([1, 2, 3, 4, 5, 6, 7]);
  await inTurn([], 3, async () => expect.fail("rien à faire"));
});
it("résume ce qui marche et ce que cela a coûté", () => {
  expect(trySummary(2, [r("ok", 0.02), r("warn", 0.01)])).toBe("Tout marche, 1 à voir · 0,03 $");
  expect(trySummary(2, [r("ok", null), r("fail", null)])).toBe("1 sur 2 marchent");
});
