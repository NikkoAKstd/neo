import { describe, expect, it } from "vitest";
import { MAX_SECONDS, wavBytes } from "./voices";

const text = (b: Uint8Array, at: number) => String.fromCharCode(...b.slice(at, at + 4));

describe("wavBytes", () => {
  it("writes a mono 16-bit WAV, mixing the channels", () => {
    const b = wavBytes([new Float32Array([1, 0]), new Float32Array([1, -1])], 24000);
    const v = new DataView(b.buffer);
    expect([text(b, 0), text(b, 8), text(b, 36)]).toEqual(["RIFF", "WAVE", "data"]);
    expect(v.getUint16(22, true)).toBe(1);
    expect(v.getUint32(24, true)).toBe(24000);
    expect(v.getUint32(40, true)).toBe(4);
    expect([v.getInt16(44, true), v.getInt16(46, true)]).toEqual([32767, -16384]);
  });
  it("keeps at most three minutes", () => {
    const b = wavBytes([new Float32Array((MAX_SECONDS + 5) * 10)], 10);
    expect(b.length).toBe(44 + MAX_SECONDS * 10 * 2);
  });
});
