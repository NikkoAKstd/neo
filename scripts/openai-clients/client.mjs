// neo's /v1 with the official OpenAI client for JavaScript (see README.md).
import assert from "node:assert/strict";
import OpenAI from "openai";

// The two settings a program changes; `maxRetries` stays at its default, as in a real one.
const client = new OpenAI({ baseURL: process.env.NEO_URL, apiKey: process.env.NEO_KEY });
const model = "neo/default";
const ask = (content, more = {}) => client.chat.completions.create({ model, messages: [{ role: "user", content }], ...more });

const ids = [];
for await (const m of client.models.list()) ids.push(m.id);
assert.deepEqual(ids, [model]);
assert.equal((await client.models.retrieve(model)).id, model);

const whole = await ask("javascript whole", { temperature: 0.2, max_completion_tokens: 100 });
assert.equal(whole.choices[0].message.content, "Hello there");
assert.equal(whole.choices[0].finish_reason, "stop");
assert.ok(whole.usage.total_tokens > 0);

let text = "";
let usage;
for await (const chunk of await ask("javascript stream", { stream: true, stream_options: { include_usage: true } })) {
  text += chunk.choices[0]?.delta?.content ?? "";
  usage = chunk.usage ?? usage;
}
assert.equal(text, "Hello there");
assert.ok(usage.total_tokens > 0);

const tools = [{ type: "function", function: { name: "f" } }];
await assert.rejects(ask("x", { tools }), (e) => e instanceof OpenAI.BadRequestError && e.param === "tools");
await assert.rejects(client.chat.completions.create({ model: "gpt-5", messages: [{ role: "user", content: "x" }] }), OpenAI.NotFoundError);
// A turn that fails is not sent again: it may have acted.
await assert.rejects(ask("javascript fails"), OpenAI.InternalServerError);
const stranger = new OpenAI({ baseURL: process.env.NEO_URL, apiKey: "sk-neo-unknown" });
await assert.rejects(stranger.models.list(), OpenAI.AuthenticationError);
console.log("javascript ok");
