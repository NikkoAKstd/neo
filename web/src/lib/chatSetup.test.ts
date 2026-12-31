import { describe, expect, it } from "vitest";
import { addressProblem, channelId, isGuid, setupReason, slackCreateUrl } from "./chatSetup";

describe("channelId", () => {
  it("prend l'identifiant dans le lien d'un canal", () => {
    expect(channelId("slack", "https://acme.slack.com/archives/C0123456789")).toBe("C0123456789");
    expect(channelId("slack", " https://app.slack.com/client/T01/C0123456789/thread ")).toBe("C0123456789");
    expect(channelId("teams", "https://teams.microsoft.com/l/channel/19%3Aabc%40thread.tacv2/General?groupId=1&tenantId=2")).toBe("19:abc@thread.tacv2");
  });
  it("laisse tel quel ce qui n'est pas un lien de canal", () => {
    expect(channelId("slack", " C1 ")).toBe("C1");
    expect(channelId("teams", "19:abc@thread.tacv2")).toBe("19:abc@thread.tacv2");
    expect(channelId("slack", "https://example.com/x")).toBe("https://example.com/x");
    expect(channelId("teams", "https://teams.microsoft.com/l/channel/%E0%A4%A/x")).toContain("%E0%A4%A");
  });
});

describe("addressProblem", () => {
  it("accepte une adresse https publique", () => {
    expect(addressProblem("https://neo.example.com")).toBe("");
  });
  it.each(["", "neo.example.com", "http://neo.example.com", "https://localhost:8080", "https://192.168.1.4", "https://172.20.0.2", "https://neo.local", "https://[::1]"])("refuse « %s »", (u) => {
    expect(addressProblem(u)).not.toBe("");
  });
});

it("reconnaît un identifiant Microsoft", () => {
  expect(isGuid(" 11111111-2222-3333-4444-555555555555 ")).toBe(true);
  expect(isGuid("1111111122223333444455555555555555-5")).toBe(false);
});

it("met le manifeste entier dans l'adresse de Slack", () => {
  const m = "a: b # c\n  - d&e";
  expect(new URL(slackCreateUrl(m)).searchParams.get("manifest_yaml")).toBe(m);
});

it("montre tel quel un motif inconnu", () => {
  expect(setupReason("slack", "ekm_access_denied")).toContain("ekm_access_denied");
});
