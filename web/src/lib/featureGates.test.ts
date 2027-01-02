import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { CHOSEN_BY, isOff, SWITCHES } from "./featureGates";

const values: Record<string, boolean> = { "chat.slack.enabled": true, "chat.teams.enabled": false };
const value = (k: string) => values[k];

describe("isOff", () => {
  it("hides the settings of a feature that is off, never its switch", () => {
    expect(isOff("chat.teams.channels", value)).toBe(true);
    expect(isOff("chat.teams.enabled", value)).toBe(false);
    expect(isOff("chat.slack.channels", value)).toBe(false);
    // Common to both messengers: shown while one is on.
    expect(isOff("chat.public_url", value)).toBe(false);
    expect(isOff("chat.public_url", () => false)).toBe(true);
    expect(isOff("chat.public_url", () => undefined)).toBe(false);
  });

  it("hides a nested feature with the one around it, and keeps what is read anyway", () => {
    const off = (sw: string) => (k: string) => (k === sw ? false : true);
    expect(isOff("skills.hub.timeout_s", off("skills.enabled"))).toBe(true);
    expect(isOff("skills.hub.timeout_s", off("skills.hub.enabled"))).toBe(true);
    expect(isOff("skills.locked", off("skills.hub.enabled"))).toBe(false);
    expect(isOff("rooms.max_members", off("rooms.enabled"))).toBe(false);
  });

  it("leaves out the settings of the value that is not chosen", () => {
    expect(isOff("memory.http.url", () => "")).toBe(true);
    expect(isOff("memory.http.url", () => "http")).toBe(false);
    expect(isOff("memory.http.url", () => undefined)).toBe(false);
  });

  it("only names switches that exist, so that a rename cannot hide a setting for good", () => {
    const meta = readFileSync(`${process.cwd()}/src/lib/configMeta.ts`, "utf8");
    for (const sw of [...SWITCHES, ...CHOSEN_BY]) expect(meta).toContain(`"${sw}": e(`);
  });
});
