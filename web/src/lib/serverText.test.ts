import { expect, it } from "vitest";
import { doctorText, toolsetLabel } from "./serverText";

it("says the doctor's findings in the language of the interface", () => {
  expect(doctorText("the tool daemon answers")).toBe("le démon d'outils répond");
  expect(doctorText("local: key present")).toBe("local : clé présente");
  expect(doctorText("codex: command codex not found on PATH")).toBe("codex : commande codex introuvable sur le serveur");
  expect(doctorText("codex: command codex found")).toBe("codex : commande codex trouvée");
});
it("says what the real try of an account saw", () => {
  expect(doctorText("claude-opus: answers and calls tools (1.2 s)")).toBe("claude-opus : répond et appelle les outils (1,2 s)");
  expect(doctorText('voice: said "Bonjour.", heard "music"')).toBe("voix : a dit « Bonjour. », a entendu « music »");
  expect(doctorText("GitLab: signed in as octo, repositories: 12")).toBe("GitLab : connecté en tant que octo, dépôts : 12");
});
it("keeps an unknown text as the server wrote it", () => {
  expect(doctorText("disk is almost full")).toBe("disk is almost full");
  expect(toolsetLabel("plugin-x", "Plugin X")).toBe("Plugin X");
});
