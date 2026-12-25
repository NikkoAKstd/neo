import { describe, expect, it } from "vitest";
import { keyBytes, pushState, type Env } from "./webpush";

const base: Env = { hasPush: true, hasNotification: true, permission: "default", ios: false, standalone: false, subscribed: false };

describe("pushState", () => {
  it("propose d'activer quand tout est disponible", () => {
    expect(pushState(base)).toBe("off");
  });
  it("est actif seulement avec la permission ET un abonnement", () => {
    expect(pushState({ ...base, permission: "granted", subscribed: true })).toBe("on");
    expect(pushState({ ...base, permission: "granted", subscribed: false })).toBe("off");
  });
  it("une permission refusée l'emporte", () => {
    expect(pushState({ ...base, permission: "denied", subscribed: true })).toBe("denied");
  });
  it("sur iPhone, dans Safari, demande d'installer la WebUI à l'écran d'accueil", () => {
    expect(pushState({ ...base, hasPush: false, ios: true })).toBe("needs-install");
    expect(pushState({ ...base, hasNotification: false, ios: true })).toBe("needs-install");
  });
  it("installée mais sans push (iOS trop ancien), ou hors iOS : non pris en charge", () => {
    expect(pushState({ ...base, hasPush: false, ios: true, standalone: true })).toBe("unsupported");
    expect(pushState({ ...base, hasPush: false })).toBe("unsupported");
  });
});

describe("keyBytes", () => {
  it("décode le base64url sans bourrage, tirets et soulignés compris", () => {
    expect(Array.from(keyBytes("-_8"))).toEqual([251, 255]);
    expect(Array.from(keyBytes("AQID"))).toEqual([1, 2, 3]);
  });
  it("une clé VAPID fait 65 octets et commence par 0x04", () => {
    const k = keyBytes("BP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8");
    expect(k.length).toBe(65);
    expect(k[0]).toBe(4);
  });
});
