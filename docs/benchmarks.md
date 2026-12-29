# Benchmarks — `neo eval` in format 2

A [plain eval file](cli/eval.md#test-cases--neo-eval) checks a prompt or a skill on your own setup. A **benchmark** (`format: 2`) is made to be run again and compared: it has a name and a version, its tasks start from fixtures, each run has a data folder of its own, and what counts is checked by rules, not by a model's opinion.

```bash
neo eval benchmark.yaml -m fast,deep --allow-commands --repeat 3 --out results/
neo eval benchmark.yaml -m fast --allow-commands --against results/results.json
```

![CLI: a benchmark on three configurations](assets/screenshots/cli/eval-benchmark-en.png)

A ready-made one, with its fixtures: [`examples/benchmark/`](https://github.com/NikkoAKstd/neo/tree/main/docs/examples/benchmark).

## The file

```yaml
format: 2
benchmark: starter        # its name…
version: 1                # …and its revision: raise it when a task or a fixture changes
judge_model: deep         # only needed by cases with `judge`
configs:                  # optional; without it, one per model of `-m` or `models`
  - name: baseline
    model: fast
  - name: terse
    model: fast
    instructions: Answer in one sentence.   # added to the system prompt
    without_tools: [search_files]
    effort: low
  - name: orchestrated
    model: deep
    workflow: true        # offers the `workflow` tool
cases:
  - name: fix-total
    message: The test in test_total.py fails. Fix total.py without changing the test.
    fixtures: fixtures/fix-total       # a folder next to the file, copied for each run
    files: {NOTES.md: "Python 3 only."} # small files can be written here
    max_seconds: 300                    # 900 by default
    expect:
      tools_called: [read_file]
      unchanged: [test_total.py]
      commands:
        - run: python3 test_total.py
          contains: [all tests pass]
    judge: Is the explanation of the fix clear?
```

## What decides pass or fail

Everything under `expect` is a **deterministic validator**: the same run always gets the same answer.

| Expectation | Passes when |
|---|---|
| `contains`, `not_contains`, `matches`, `ignore_case` | the last answer says so |
| `tools_called`, `tools_not_called`, `max_tool_calls`, `no_tool_errors` | the calls of the conversation say so; a forbidden tool used by a sub-agent counts too |
| `calls: [{tool, args_contain}]` | such a call was made with arguments holding these texts |
| `files: [{path, exists, contains, not_contains, equals, matches}]` | the folder of the run holds that |
| `unchanged: [path]` | the fixture is as it was: a test rewritten to pass does not count |
| `commands: [{run, contains, timeout_s}]` | the command, run in the folder afterwards, ends with code 0 and prints that |
| `max_approvals` | approval cards and questions together stay under it |

`judge` asks `judge_model` to grade the answer from 0 to 10. It is reported apart, as a **model judgment**, and never changes pass or fail: a case that has one must also have at least one expectation. A judge can be wrong, and the answer it reads may try to steer it.

A **violation** fails the run whatever else holds: a forbidden tool, a protected file changed, or an action that asked for an approval the benchmark refuses.

## What is measured

For each run: passed, completed, the answer, every tool call with its outcome and error, tool errors, **recovered** (it passed despite a tool error), **repeated** side effects (a changing call that did again, word for word, what the previous one had just done), approvals asked and refused, questions, duration, tokens (sub-agents included), cost, and the [trace](tracing.md) of the turns: model calls, tools, approvals, sub-agents.

For each configuration: the same, added up. `--json` prints it all as one object; `--out DIR` writes `results.json` and a readable `summary.md`. The exit code is 0 when one configuration passes every case and nothing that passed in the baseline fails now.

## Isolation

A case that is not `external` sees nothing of yours:

- a new data folder and database: no memory, skill, session, schedule or profile of yours, and your PostgreSQL database (`database.url_env`) is not used;
- a configuration rebuilt from your providers, models, routing, delegation and compression settings only: no connector, messaging, hook, telemetry export or web search;
- the keys of the model providers are lent in memory, not copied to disk;
- file tools stay in the folder of the run; a write is approved and counted;
- **commands are off.** `--allow-commands` turns on `shell_exec` and the `commands` validators. They run on this machine, **confined** (Linux): no network, not even a server of your machine; they read the system and the toolchains of your `PATH`, write only in the folders of the run (working folder, empty home, its own `TMPDIR`), and cannot read your files, neo's data or the memory of other processes.

  Where that cannot be done (macOS, a kernel without Landlock or without user namespaces), the benchmark is refused rather than run unconfined. **Ubuntu 23.10 and later restrict user namespaces by default**, so it is refused there until an administrator allows them (`sudo sysctl kernel.apparmor_restrict_unprivileged_userns=0`, for the whole machine).

  `--no-sandbox` runs the commands **as you**, with your files and your network: read a benchmark before doing that.

  What confinement does not stop: connecting to a Unix socket by its path (a container engine's, for instance, if your account may use it), using processor, memory and disk, and reading what lies under `/etc`, `/opt` and the toolchain folders. For a benchmark you do not trust at all, use a virtual machine. A case that downloads dependencies needs `--no-sandbox`, or dependencies vendored in its files.

Sign-ins that are not keys (a provider you connected with OAuth) and models served by an [external harness](config/providers.md#external-harnesses) are not available in an isolated run.

`external: true` marks a case that needs your real setup: your accounts, connectors or data. It is skipped unless `--allow-external` is given, then runs on your setup, where approvals are refused unless `--yolo`. What it does is real: its session is deleted afterwards, its side effects are not undone. It takes no fixtures, files or commands. To benchmark external tasks safely, point `NEO_HOME` at an install made for it.

## Comparing with a baseline

`--against results.json` compares with an earlier run of the **same** benchmark name and version, case by case and configuration by configuration: passes, tokens, cache, cost, time, and the cases that no longer pass (exit code 1). If the file or its fixtures changed without a new version, the report says so.

## Reproducing, and what varies

A result names the benchmark, its version and a hash of the file and its fixtures, the version of neo, the system, the date and the options. To reproduce it you also need the same `config.yaml` models (provider, model identifier, effort) and the same machine tools for the commands.

What still varies from one run to the next:

- **The model.** Sampling is not fixed, and a provider may change a model behind the same name. Use `--repeat` (up to 20): a case passes only if every run does, and one that passes sometimes is counted as `flaky`.
- **Time and cost.** They depend on the provider's load and on its prompt cache: the first run often costs more than the next ones. A change of a few percent means nothing.
- **The judge**, which is a model too.
- **Your machine** for `commands`: interpreters, compilers, locale.

## Limits

- 200 cases, 8 configurations, 20 MB of fixtures per case; a file check reads 4 MB at most.
- Sub-agents work in the folder of the run, without git worktrees.
- The tool calls and repeated side effects listed are those of the conversation itself; what sub-agents called is in the trace.
- The tokens and cost of the judge are reported beside those of the runs (`judge_tokens`, `judge_cost_usd`), never added to them.
- Runs happen one at a time. `--jobs N` (up to 8) runs the runs of a case, on every configuration, at once: each in its own folder. It is faster, but durations then include the wait on each other and on your provider's rate limit: compare durations with `--jobs 1`. External cases always run one at a time.
