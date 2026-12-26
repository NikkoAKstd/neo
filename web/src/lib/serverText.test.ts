import { expect, it } from "vitest";
import { doctorText, toolsetLabel } from "./serverText";

it("says the doctor's findings in the language of the interface", () => {
  expect(doctorText("the tool daemon answers")).toBe("le démon d'outils répond");
  expect(doctorText("local: key present")).toBe("local\u00a0: clé présente");
  expect(doctorText("codex: command codex not found on PATH")).toBe("codex\u00a0: commande codex introuvable sur le serveur");
  expect(doctorText("codex: command codex found")).toBe("codex\u00a0: commande codex trouvée");
});
it("says what the real try of an account saw", () => {
  expect(doctorText("claude-opus: answers and calls tools (1.2 s)")).toBe("claude-opus\u00a0: répond et appelle les outils (1,2 s)");
  expect(doctorText('voice: said "Bonjour.", heard "music"')).toBe("voix\u00a0: a dit «\u00a0Bonjour.\u00a0», a entendu «\u00a0music\u00a0»");
  expect(doctorText("GitLab: signed in as octo, repositories: 12")).toBe("GitLab\u00a0: connecté en tant que octo, dépôts\u00a0: 12");
});
it("keeps an unknown text as the server wrote it", () => {
  expect(doctorText("disk is almost full")).toBe("disk is almost full");
  expect(toolsetLabel("plugin-x", "Plugin X")).toBe("Plugin X");
});
