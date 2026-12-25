import { expect, it, vi } from "vitest";
import { hasUnsaved, holdUnsaved, mayLeaveWith } from "./unsaved";

it("asks only while something is unsaved", async () => {
  const ask = vi.fn(async () => false);
  expect(await mayLeaveWith(ask)).toBe(true);
  expect(ask).not.toHaveBeenCalled();
  const a = holdUnsaved();
  const b = holdUnsaved();
  expect(await mayLeaveWith(ask)).toBe(false);
  a();
  expect(hasUnsaved()).toBe(true);
  b();
  b();
  expect(hasUnsaved()).toBe(false);
  expect(await mayLeaveWith(ask)).toBe(true);
  expect(ask).toHaveBeenCalledTimes(1);
});
