# Programs of others against neo's API

Four programs call neo's `/v1` as they are installed: only the address, the key and the name of the model change.

| File | Program |
|---|---|
| `client.py`, `client.mjs` | the official OpenAI libraries for Python and JavaScript |
| `ai-sdk.mjs` | the AI SDK of Vercel |
| `llm-cli.py` | `llm`, a program of the command line |

`crates/server/tests/connectors/programs.rs` starts a server and a fake model, and runs them; nothing leaves the machine.

```sh
cd scripts/openai-clients
npm ci --ignore-scripts
python3 -m venv .venv && .venv/bin/pip install --require-hashes -r requirements.txt
cd ../..
PATH="$PWD/scripts/openai-clients/.venv/bin:$PATH" node scripts/connectors.mjs programs --contract
```

The `equipped` job of the CI does the same. With a real model: [the tests with the real services](../../docs/contributing/connector-tests.md).

Dependabot proposes the new versions. By hand, for Python: `printf 'openai\nllm\n' | pip-compile --allow-unsafe --generate-hashes --no-header --no-annotate --strip-extras -o requirements.txt -`.
