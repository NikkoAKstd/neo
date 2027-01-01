// A case for `neo eval`, made from a conversation whose answer was rated bad (#160). Tested in evalCase.test.ts.

export type EvalCase = { agent?: string; model?: string; /** The person's messages, up to the bad answer. */ messages: string[]; expected: string };

/** A JSON string is a valid YAML string: nothing of the conversation can change the shape of the file. */
const s = (v: string) => JSON.stringify(v);

export function evalCase({ agent, model, messages, expected }: EvalCase): string {
  const [first = "", ...then] = messages;
  return [
    "# A test case made from a bad answer. Read it again: it holds your messages as you wrote them.",
    "# Run it with: neo eval <this file>",
    ...(agent ? [`profile: ${s(agent)}`] : []),
    ...(model ? [`model: ${s(model)}`] : []),
    "cases:",
    `  - name: ${s(first.replace(/\s+/g, " ").slice(0, 60))}`,
    `    message: ${s(first)}`,
    ...(then.length ? [`    then: [${then.map(s).join(", ")}]`] : []),
    "    expect:",
    `      contains: [${s(expected)}]`,
    "      ignore_case: true",
    "",
  ].join("\n");
}
