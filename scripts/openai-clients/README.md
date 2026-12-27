# The official OpenAI clients against neo

`client.py` and `client.mjs` call neo's `/v1` with the OpenAI client of each language: only the address, the key and the name of the model change. `crates/server/tests/openai_clients.rs` starts a server and a fake model, and runs both; nothing leaves the machine.

```sh
cd scripts/openai-clients
npm ci --ignore-scripts
python3 -m venv .venv && .venv/bin/pip install --require-hashes -r requirements.txt
cd ../..
PATH="$PWD/scripts/openai-clients/.venv/bin:$PATH" cargo test -p neo-server --test openai_clients -- --ignored
```

The `test` job of the CI does the same. Dependabot proposes the new versions of both clients. By hand, for Python: `echo openai | pip-compile --generate-hashes --no-header --no-annotate --strip-extras -o requirements.txt -`.
