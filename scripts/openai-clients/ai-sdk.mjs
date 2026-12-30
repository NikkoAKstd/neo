// neo's /v1 with the AI SDK of Vercel, as an application uses it (see README.md).
import assert from "node:assert/strict";
import { createOpenAICompatible } from "@ai-sdk/openai-compatible";
import { APICallError, generateText, streamText } from "ai";

const { NEO_URL: baseURL, NEO_KEY: apiKey, NEO_STEP: step } = process.env;
const asked = JSON.parse(process.env.NEO_ASK);
// A real model answers as it likes: its words are not compared.
const real = process.env.NEO_REAL === "1";
const neo = (more = {}) => createOpenAICompatible({ name: "neo", baseURL, apiKey, includeUsage: true, ...more })("neo/default");
// A turn may act: this client would send a failed one again by itself, whatever the server says.
const ask = (prompt, more = {}) => generateText({ model: neo(), prompt, maxRetries: 0, ...more });
const status = (code) => (e) => APICallError.isInstance(e) && e.statusCode === code;

if (step === "limit") {
  await ask(asked.whole);
  await assert.rejects(ask(asked.whole), (e) => status(429)(e) && Number(e.responseHeaders["retry-after"]) > 0);
} else {
  const whole = await ask(asked.whole);
  assert.ok(real ? whole.text.trim() : whole.text === "Hello there", "the whole answer");
  assert.equal(whole.finishReason, "stop");
  assert.ok(whole.usage.totalTokens > 0);

  const stream = streamText({ model: neo(), prompt: asked.stream, maxRetries: 0 });
  let text = "";
  for await (const piece of stream.textStream) text += piece;
  assert.ok(real ? text.trim() : text === "Hello there", "the streamed answer");
  assert.ok((await stream.usage).totalTokens > 0);

  const write = await ask(asked.write, { model: neo({ headers: { "X-Neo-Conversation": "write" } }) });
  assert.ok(real ? write.text.trim() : write.text === "Finished.", "the answer after the approval");

  if (!real) await assert.rejects(ask(asked.fails), status(500));
  await assert.rejects(ask(asked.whole, { model: neo({ apiKey: "sk-neo-unknown" }) }), status(401));
}
console.log("ok");
