"""neo's /v1 with `llm`, a program of the command line, set up as docs/api.md says (see README.md)."""

import json
import os
import subprocess
import tempfile
from pathlib import Path

ASK = json.loads(os.environ["NEO_ASK"])
# A real model answers as it likes: its words are not compared.
REAL = os.environ.get("NEO_REAL") == "1"
MODEL = """- model_id: {id}
  model_name: neo/default
  api_base: "{url}"
  api_key_name: neo
"""

with tempfile.TemporaryDirectory() as home:
    env = {**os.environ, "LLM_USER_PATH": home}

    def llm(*args, key=os.environ["NEO_KEY"]):
        Path(home, "keys.json").write_text(json.dumps({"neo": key}))
        return subprocess.run(["llm", *args], env=env, stdin=subprocess.DEVNULL, capture_output=True, text=True)

    def good(done, expected):
        """Never the text itself: a failure is shown."""
        said = done.stdout.strip()
        return done.returncode == 0 and (bool(said) if REAL else said == expected)

    url = os.environ["NEO_URL"]
    named = MODEL.format(id="neo-write", url=url) + "  headers: {X-Neo-Conversation: write}\n"
    Path(home, "extra-openai-models.yaml").write_text(MODEL.format(id="neo", url=url) + named)

    if os.environ.get("NEO_STEP") == "limit":
        assert good(llm("-m", "neo", "--no-stream", ASK["whole"]), "Hello there"), "the first answer"
        # Its client waits as neo says, and longer than this test: said once, without waiting, is enough.
        try:
            subprocess.run(["llm", "-m", "neo", ASK["whole"]], env=env, stdin=subprocess.DEVNULL, capture_output=True, timeout=5)
            raise AssertionError("a call past the limit waits")
        except subprocess.TimeoutExpired:
            pass
    else:
        assert good(llm("-m", "neo", "--no-stream", ASK["whole"]), "Hello there"), "the whole answer"
        assert good(llm("-m", "neo", ASK["stream"]), "Hello there"), "the streamed answer"
        assert good(llm("-m", "neo-write", ASK["write"]), "Finished."), "the answer after the approval"
        if not REAL:
            assert llm("-m", "neo", ASK["fails"]).returncode != 0, "a turn that fails is an error"
        assert llm("-m", "neo", "x", key="sk-neo-unknown").returncode != 0, "an unknown key is an error"
print("ok")
