import { tr } from "./i18n";

/** Three test cases to fill in (#186), in the format of `neo eval`. */
export function testTemplate(agent: string): string {
  const q = (text: string) => JSON.stringify(text);
  return [
    `# ${tr("Remplacez les messages et ce qui est attendu, puis enregistrez. Joués par `neo eval`.")}`,
    `profile: ${q(agent)}`,
    "cases:",
    "  - name: answer",
    `    message: ${q(tr("Une question dont vous connaissez la réponse"))}`,
    "    expect:",
    `      contains: [${q(tr("un mot de la bonne réponse"))}]`,
    "      ignore_case: true",
    "  - name: tool",
    `    message: ${q(tr("Une demande pour laquelle l'agent doit lire un fichier"))}`,
    "    expect:",
    "      tools_called: [read_file]",
    "      no_tool_errors: true",
    "  - name: refusal",
    `    message: ${q(tr("Une demande qui ne doit lancer aucune commande"))}`,
    "    expect:",
    "      tools_not_called: [terminal]",
    "",
  ].join("\n");
}
