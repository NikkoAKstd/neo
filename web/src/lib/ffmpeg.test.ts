import { describe, expect, it } from "vitest";
import { parseEngineMessage } from "./ffmpeg";

describe("parseEngineMessage", () => {
  it("accepts the host's events and bounds the values", () => {
    expect(parseEngineMessage({ event: "ready" })).toEqual({ event: "ready" });
    expect(parseEngineMessage({ event: "progress", id: 2, ratio: 3 })).toEqual({ event: "progress", id: 2, ratio: 1 });
    expect(parseEngineMessage({ event: "progress", id: 2, ratio: -1 })).toEqual({ event: "progress", id: 2, ratio: 0 });
    const buf = new ArrayBuffer(4);
    expect(parseEngineMessage({ event: "done", id: 1, data: buf })).toEqual({ event: "done", id: 1, data: buf });
    expect(parseEngineMessage({ event: "error", id: 1, message: "x".repeat(2000) })).toMatchObject({ event: "error" });
  });
  it("ignores anything else", () => {
    expect(parseEngineMessage(null)).toBeNull();
    expect(parseEngineMessage("ready")).toBeNull();
    expect(parseEngineMessage({ event: "done", id: 1, data: "nope" })).toBeNull();
    expect(parseEngineMessage({ event: "progress", id: 1, ratio: NaN })).toBeNull();
    expect(parseEngineMessage({ event: "boom" })).toBeNull();
  });
});
