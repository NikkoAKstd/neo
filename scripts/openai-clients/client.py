"""neo's /v1 with the official OpenAI client for Python (see README.md)."""

import json
import os

import openai

ASK = json.loads(os.environ["NEO_ASK"])
# A real model answers as it likes: its words are not compared.
REAL = os.environ.get("NEO_REAL") == "1"
# The two settings a program changes; `max_retries` stays at its default, as in a real one.
client = openai.OpenAI(base_url=os.environ["NEO_URL"], api_key=os.environ["NEO_KEY"])
MODEL = "neo/default"


def ask(text, **more):
    return client.chat.completions.create(
        **{"model": MODEL, "messages": [{"role": "user", "content": text}], **more}
    )


def refused(kind, call):
    try:
        call()
    except kind as e:
        return e
    raise AssertionError(f"{kind.__name__} expected")


def good(text, expected):
    """Never the text itself: a failure is shown."""
    return bool(text.strip()) if REAL else text == expected


if os.environ.get("NEO_STEP") == "limit":
    ask(ASK["whole"])
    client.max_retries = 0
    e = refused(openai.RateLimitError, lambda: ask(ASK["whole"]))
    assert int(e.response.headers["retry-after"]) > 0
else:
    assert [m.id for m in client.models.list()] == [MODEL]
    assert client.models.retrieve(MODEL).id == MODEL

    whole = ask(ASK["whole"], temperature=0.2, max_completion_tokens=100)
    assert good(whole.choices[0].message.content, "Hello there"), "the whole answer"
    assert whole.choices[0].finish_reason == "stop"
    assert whole.usage.total_tokens == whole.usage.prompt_tokens + whole.usage.completion_tokens > 0

    text, usage = "", None
    for chunk in ask(ASK["stream"], stream=True, stream_options={"include_usage": True}):
        if chunk.choices:
            text += chunk.choices[0].delta.content or ""
        usage = chunk.usage or usage
    assert good(text, "Hello there"), "the streamed answer"
    assert usage.total_tokens > 0

    write = ask(ASK["write"], extra_headers={"X-Neo-Conversation": "write"})
    assert good(write.choices[0].message.content, "Finished."), "the answer after the approval"

    e = refused(openai.BadRequestError, lambda: ask("x", tools=[{"type": "function", "function": {"name": "f"}}]))
    assert e.param == "tools" and e.code == "unsupported_parameter"
    refused(openai.NotFoundError, lambda: ask("x", model="gpt-5"))
    # A turn that fails is not sent again: it may have acted.
    if not REAL:
        refused(openai.InternalServerError, lambda: ask(ASK["fails"]))
    client.api_key = "sk-neo-unknown"
    refused(openai.AuthenticationError, lambda: ask("x"))
print("ok")
