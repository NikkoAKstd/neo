import { describe, expect, it, vi } from "vitest";
import { followDrain, type Maintenance } from "./maintenance";

const waiting: Maintenance = { draining: { since_ms: 0, deadline_ms: 1 }, message: null, holding: 1 };

describe("followDrain", () => {
  it("dit vrai quand le serveur tombe, et montre ce qu'il attend", async () => {
    const probe = vi.fn().mockResolvedValueOnce(waiting).mockRejectedValueOnce(new Error("down"));
    const seen = vi.fn();
    await expect(followDrain(seen, probe, async () => {})).resolves.toBe(true);
    expect(seen).toHaveBeenCalledWith(waiting);
  });

  it("dit faux quand le redémarrage est annulé", async () => {
    const probe = vi.fn().mockResolvedValueOnce(waiting).mockResolvedValue({ draining: null, message: null });
    await expect(followDrain(() => {}, probe, async () => {})).resolves.toBe(false);
  });
});
