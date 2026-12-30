// neo's /v1 with the official OpenAI client for JavaScript (see README.md).
import assert from "node:assert/strict";
import OpenAI from "openai";

const { NEO_URL: baseURL, NEO_KEY: apiKey, NEO_STEP: step } = process.env;
const asked = JSON.parse(process.env.NEO_ASK);
// A real model answers as it likes: its words are not compared.
const real = process.env.NEO_REAL === "1";
// The two settings a program changes; `maxRetries` stays at its default, as in a real one.
const client = new OpenAI({ baseURL, apiKey });
const model = "neo/default";
const ask = (content, more = {}, options = {}) =>
  client.chat.completions.create({ model, messages: [{ role: "user", content }], ...more }, options);

if (step === "limit") {
  await ask(asked.whole);
  await assert.rejects(ask(asked.whole, {}, { maxRetries: 0 }), (e) => e instanceof OpenAI.RateLimitError && Number(e.headers.get("retry-after")) > 0);
} else {
  const ids = [];
  for await (const m of client.models.list()) ids.push(m.id);
  assert.deepEqual(ids, [model]);
  assert.equal((await client.models.retrieve(model)).id, model);

  const whole = await ask(asked.whole, { temperature: 0.2, max_completion_tokens: 100 });
  const said = whole.choices[0].message.content;
  assert.ok(real ? said.trim() : said === "Hello there", "the whole answer");
  assert.equal(whole.choices[0].finish_reason, "stop");
  assert.ok(whole.usage.total_tokens > 0);

  let text = "";
  let usage;
  for await (const chunk of await ask(asked.stream, { stream: true, stream_options: { include_usage: true } })) {
    text += chunk.choices[0]?.delta?.content ?? "";
    usage = chunk.usage ?? usage;
  }
  assert.ok(real ? text.trim() : text === "Hello there", "the streamed answer");
  assert.ok(usage.total_tokens > 0);

  const write = await ask(asked.write, {}, { headers: { "X-Neo-Conversation": "write" } });
  const done = write.choices[0].message.content;
  assert.ok(real ? done.trim() : done === "Finished.", "the answer after the approval");

  const tools = [{ type: "function", function: { name: "f" } }];
  await assert.rejects(ask("x", { tools }), (e) => e instanceof OpenAI.BadRequestError && e.param === "tools");
  await assert.rejects(ask("x", { model: "gpt-5" }), OpenAI.NotFoundError);
  // A turn that fails is not sent again: it may have acted.
  if (!real) await assert.rejects(ask(asked.fails), OpenAI.InternalServerError);
  const stranger = new OpenAI({ baseURL, apiKey: "sk-neo-unknown" });
  await assert.rejects(stranger.models.list(), OpenAI.AuthenticationError);
}
console.log("ok");
