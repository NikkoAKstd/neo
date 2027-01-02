# Test cases with `neo eval`

Checking your agents and comparing models on your own cases. [The CLI](../cli.md).

## Test cases — `neo eval`

To validate a prompt, a skill or a custom agent before turning it on, on a cheap model:

```yaml
model: fast                   # optional (otherwise the profile's model); `profile:` too
cases:
  - name: capital
    message: "What is the capital of France?"   # `/skill-name …` tests a skill
    then: ["In one word?"]    # optional: the rest of the conversation; `expect` looks at the last answer
    expect:
      contains: [Paris]       # each one must appear in the answer
      not_contains: [Lyon]
      matches: "(?i)^paris"   # a regular expression
      ignore_case: true       # for contains / not_contains
      tools_called: [read_file]
      tools_not_called: [terminal]
      max_tool_calls: 5
      no_tool_errors: true
```

Each case runs in a fresh session, deleted afterwards (`--keep` keeps it; `model:` can also be set per case). Without `--yolo`, an action that asks for an approval is refused: nothing is changed unless you wanted it. The report is one `PASS`/`FAIL` line per case (with the expectations not met), then a total: tokens, share read from the cache, cost; `--json` writes a single object `{type:"eval", passed, failed, cases:[…]}`. 200 cases at most, 512 KB.

An agent does not answer the same way twice. `--repeat 3` plays each case three times: one that passes only sometimes is shown as `FLAKY 2/3` and counts as failed. Tokens, cost and duration are those of all the runs.

`--max-cost 0.50` starts no further case once that many US dollars are spent: the run says how many cases were left and exits with 1. The case under way is finished, so the total can go a little above. It needs the price of the models (from the provider or `config.yaml`).

### Comparing models on your cases

To choose a model, give several: `neo eval cases.yaml -m fast,deep,local`, or `models: [fast, deep, local]` in the file. Each case is played on each one (eight models at most).

![CLI: neo eval on three models](../assets/screenshots/cli/eval-en.png)

The first table gives the result and the duration of each case, the second the total of each model: cases passed, average duration, tokens, share read from the cache, cost. The last line names the cheapest of those that pass everything; if a price is missing, the fastest.

- `-m` replaces all the file's models, including a case's `model:`. An unknown name is refused before the first call.
- An answer given by a fallback model counts as a failure: it says nothing about the model being tried.
- The cost comes from the amount billed when the provider reports it, otherwise from the prices in `config.yaml`. A case played once does not prove everything: run it again before deciding.
- Exit code 0 as soon as one model passes all the cases. With `--json`: `{type:"eval", models:[…], cases:[…]}`.

### Measuring a change: `--against`

Does a setting, a model or a new version of neo spend less, with answers as good? Save a run, change one thing, compare:

```bash
neo eval cases.yaml --yolo --json > before.json
neo config set tools.shell.compact_output false
neo eval cases.yaml --yolo --against before.json
```

The table shows, for the cases played both times: cases passed, tokens, share read from the cache, cost, time, and the change of each. A case that no longer passes is named.

[`eval-tokens.yaml`](../examples/eval-tokens.yaml) is a ready-made set: a long code file, a long command output, a conversation, a tool looked up on demand, a question spread over many files. It writes only in the `token-check` folder of the workspace, hence `--yolo`. The models are really called, and billed. Answers vary from one run to the next: a change of a few percent means nothing.

To compare configurations on tasks with files, in isolated folders, with validators and a baseline, write a [benchmark](../benchmarks.md) (`format: 2`).
