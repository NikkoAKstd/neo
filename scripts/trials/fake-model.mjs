// Faux modèle des essais en conditions réelles : aucune clé, aucun réseau. Il répond toujours la même chose, sauf à
// `run: COMMANDE`, où il appelle l'outil shell_exec puis recopie ce que l'outil a rendu, et à `delegate: COMMANDE`, où il
// confie cette commande à un sous-agent (`child-run:`), qui la lance de même. `write: FICHIER TEXTE`, `script: CODE`
// (`\n` y est un saut de ligne) et `matrix: COMMANDE | COMMANDE` font de même avec write_file, execute_code et fan_out.
//
// Usage : node fake-model.mjs PORT [ADRESSE]   (127.0.0.1 par défaut ; 0.0.0.0 dans le pod des essais Kubernetes)
import { realpathSync } from "node:fs";
import http from "node:http";
import { fileURLToPath } from "node:url";

export const REPLY = "trial-reply";
const text = (m) => (typeof m?.content === "string" ? m.content : (m?.content ?? []).map((p) => p.text ?? "").join(""));

/** Les autres outils que le message dicte : leur nom et leurs arguments. */
function asked(said) {
  const [, file, content] = /^write: (\S+) (.+)/m.exec(said) ?? [];
  if (file) return ["write_file", { path: file, content: `${content}\n` }];
  const code = /^script: (.+)/m.exec(said)?.[1];
  if (code) return ["execute_code", { code: code.replaceAll("\\n", "\n") }];
  const items = /^matrix: (.+)/m.exec(said)?.[1].split(" | ");
  if (items) return ["fan_out", { title: "Trial", phases: [{ name: "Work", goal: "child-run: {item}", items }] }];
}

/** Ce que le modèle « décide » : un texte, ou une commande à lancer. */
export function decide({ messages = [], tools = [] }) {
  const last = messages.at(-1);
  if (last?.role === "tool") return { text: `tool said: ${text(last)}` };
  const user = messages.findLast((m) => m.role === "user");
  const said = text(user);
  const delegates = tools.some((t) => t.function?.name === "delegate_task");
  // Le résultat du sous-agent revient à la conversation avec son objectif : elle le recopie, sans le refaire.
  if (said.includes("child-run: ") && delegates) return { text: `child said: ${said}` };
  const task = /delegate: (.+)/.exec(said)?.[1];
  if (task) return delegates ? { task: `child-run: ${task}` } : { text: "no delegate_task tool" };
  const call = asked(said);
  if (call) return tools.some((t) => t.function?.name === call[0]) ? { call } : { text: `no ${call[0]} tool` };
  if (tools.some((t) => t.function?.name === "fan_out") && said.includes("tool said:")) return { text: "the report came back" };
  const command = /run: (.+)/.exec(said)?.[1];
  if (!command) return { text: REPLY };
  if (!tools.some((t) => t.function?.name === "shell_exec")) return { text: "no shell_exec tool" };
  return { command };
}

// realpath : une ConfigMap de Kubernetes monte ce fichier par un lien.
if (process.argv[1] && realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [port, host = "127.0.0.1"] = process.argv.slice(2);
  http
    .createServer((req, res) => {
      if (req.method !== "POST" || !req.url.endsWith("/chat/completions")) return void res.writeHead(404).end();
      let raw = "";
      req.on("data", (c) => (raw += c));
      req.on("end", () => {
        const body = JSON.parse(raw || "{}");
        const { text: content, command, task, call: other } = decide(body);
        const usage = { prompt_tokens: 10, completion_tokens: 5, total_tokens: 15 };
        const wanted = other ?? (command ? ["shell_exec", { command }] : task && ["delegate_task", { tasks: [{ goal: task }] }]);
        const call = wanted && { id: "call_trial", type: "function", function: { name: wanted[0], arguments: JSON.stringify(wanted[1]) } };
        const said = call ? { role: "assistant", content: "", tool_calls: [call] } : { role: "assistant", content };
        const finish_reason = call ? "tool_calls" : "stop";
        const base = { id: "trial", created: 1, model: body.model ?? "trial" };
        if (!body.stream) {
          res.writeHead(200, { "content-type": "application/json" });
          return void res.end(JSON.stringify({ ...base, object: "chat.completion", choices: [{ index: 0, message: said, finish_reason }], usage }));
        }
        res.writeHead(200, { "content-type": "text/event-stream" });
        const send = (o) => res.write(`data: ${JSON.stringify({ ...base, object: "chat.completion.chunk", ...o })}\n\n`);
        send({ choices: [{ index: 0, delta: call ? { ...said, tool_calls: [{ index: 0, ...call }] } : said, finish_reason: null }] });
        send({ choices: [{ index: 0, delta: {}, finish_reason }] });
        send({ choices: [], usage });
        res.end("data: [DONE]\n\n");
      });
    })
    .listen(Number(port), host, () => console.log(`faux modèle sur http://${host}:${port}/v1`));
}
