import { expect, it } from "vitest";
import { registerSaver, settleStudio } from "./studioSettle";

it("waits for the saves of open editors, but never forever", async () => {
  await settleStudio();
  let done = false;
  const off = registerSaver(async () => {
    await new Promise((r) => setTimeout(r, 10));
    done = true;
  });
  await settleStudio();
  expect(done).toBe(true);
  off();
  const stuck = registerSaver(() => new Promise(() => undefined));
  const t = Date.now();
  await settleStudio(20);
  expect(Date.now() - t).toBeLessThan(1000);
  stuck();
  const broken = registerSaver(() => Promise.reject(new Error("x")));
  await settleStudio();
  broken();
});
