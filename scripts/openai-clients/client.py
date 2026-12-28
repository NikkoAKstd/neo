"""neo's /v1 with the official OpenAI client for Python (see README.md)."""

import os

import openai

# The two settings a program changes; `max_retries` stays at its default, as in a real one.
client = openai.OpenAI(base_url=os.environ["NEO_URL"], api_key=os.environ["NEO_KEY"])
MODEL = "neo/default"


def ask(text, **more):
    return client.chat.completions.create(
        model=MODEL, messages=[{"role": "user", "content": text}], **more
    )


def refused(kind, call):
    try:
        call()
    except kind as e:
        return e
    raise AssertionError(f"{kind.__name__} expected")


assert [m.id for m in client.models.list()] == [MODEL]
assert client.models.retrieve(MODEL).id == MODEL

whole = ask("python whole", temperature=0.2, max_completion_tokens=100)
assert whole.choices[0].message.content == "Hello there", whole
assert whole.choices[0].finish_reason == "stop"
assert whole.usage.total_tokens == whole.usage.prompt_tokens + whole.usage.completion_tokens > 0

text, usage = "", None
for chunk in ask("python stream", stream=True, stream_options={"include_usage": True}):
    if chunk.choices:
        text += chunk.choices[0].delta.content or ""
    usage = chunk.usage or usage
assert text == "Hello there", text
assert usage.total_tokens > 0

e = refused(openai.BadRequestError, lambda: ask("x", tools=[{"type": "function", "function": {"name": "f"}}]))
assert e.param == "tools" and e.code == "unsupported_parameter", e
refused(openai.NotFoundError, lambda: client.chat.completions.create(model="gpt-5", messages=[{"role": "user", "content": "x"}]))
# A turn that fails is not sent again: it may have acted.
refused(openai.InternalServerError, lambda: ask("python fails"))
client.api_key = "sk-neo-unknown"
refused(openai.AuthenticationError, lambda: ask("x"))
print("python ok")
