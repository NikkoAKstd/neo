import { describe, expect, it } from "vitest";
import { interruptedRun, stepLabel, unknownSteps } from "./interrupted";

const run = {
  run_id: "r1",
  status: "needs_reconciliation",
  steps: [
    { step: 1, tool: "read_file", status: "interrupted", read_only: true },
    { step: 2, tool: "shell_exec", status: "unknown_outcome", read_only: false },
  ],
};

describe("un tour coupé", () => {
  it("n'est montré que s'il attend quelqu'un", () => {
    expect(interruptedRun(run)?.run_id).toBe("r1");
    expect(interruptedRun({ ...run, status: "completed" })).toBeNull();
    expect(interruptedRun(undefined)).toBeNull();
  });

  it("isole les appels au résultat inconnu", () => {
    expect(unknownSteps(interruptedRun(run)!).map((s) => s.tool)).toEqual(["shell_exec"]);
    expect(stepLabel("unknown_outcome")).toBe("résultat inconnu");
  });
});
