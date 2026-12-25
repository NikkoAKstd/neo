import { describe, expect, it } from "vitest";
import { friendlyDetail, isNetworkFailure, isRefused, reconnectLabel, secondsLeft } from "./reconnect";

describe("reconnect", () => {
  it("counts down in whole seconds, rounding up", () => {
    expect(secondsLeft(10_000, 4_500)).toBe(6);
    expect(secondsLeft(10_000, 10_000)).toBe(0);
    expect(secondsLeft(10_000, 12_000)).toBe(0);
    expect(secondsLeft(null, 1)).toBeNull();
    expect(secondsLeft(undefined, 1)).toBeNull();
  });
  it("words each state", () => {
    expect(reconnectLabel("connecting", 3)).toBe("Reconnexion en cours…");
    expect(reconnectLabel("closed", 7)).toBe("Nouvelle tentative dans 7 s.");
    expect(reconnectLabel("closed", 0)).toBe("Nouvelle tentative…");
    expect(reconnectLabel("closed", null)).toBe("Connexion au serveur perdue.");
  });
});

describe("friendlyDetail", () => {
  it("replaces raw browser errors and keeps real server messages", () => {
    expect(friendlyDetail("Failed to fetch")).toBe("Connexion au serveur perdue.");
    expect(friendlyDetail(undefined)).toBe("Connexion au serveur perdue.");
    expect(friendlyDetail("Ticket refusé (HTTP 502)")).toBe("Ticket refusé (HTTP 502).");
    expect(friendlyDetail("Déjà dit.")).toBe("Déjà dit.");
  });
});

describe("network failures and refusals", () => {
  it("recognises the browser's own words only", () => {
    expect(isNetworkFailure("Failed to fetch")).toBe(true);
    expect(isNetworkFailure("NetworkError when attempting to fetch resource.")).toBe(true);
    expect(isNetworkFailure("the tool said: failed to fetch the page")).toBe(false);
  });
  it("tells a refusal from a cut", () => {
    expect(isRefused({ conn: "closed", connDetail: "Accès refusé", retryAt: null })).toBe(true);
    expect(isRefused({ conn: "closed", connDetail: "coupé", retryAt: 12 })).toBe(false);
    expect(isRefused({ conn: "open" })).toBe(false);
  });
});
