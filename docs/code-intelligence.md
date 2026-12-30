# Code intelligence

The `code_intel` tool answers five questions about the code of a folder, next to the search and file tools:

| `action` | answer |
|---|---|
| `definition` | where `symbol` is defined, with its signature and the type or module that holds it |
| `references` | every mention of `symbol`, with the function it is in and whether it is a call; comments and strings are left out |
| `callers` | the calls of the function `symbol`, each with the function that makes it |
| `callees` | what the function `symbol` calls that the folder defines |
| `diagnostics` | where the files under `path` do not parse |

`path` narrows any of them to a folder or a file. The tool only reads: it never asks for approval, and it works
in plan mode and in read-only sub-agents. It is **off by default**:

```yaml
tools:
  code_intel:
    enabled: true
    language_server: false   # editor only, see below
    language_server_unsandboxed: false
```

The agent cannot turn it on itself: everything under `tools.` is protected from its `config` tool.

## Two backends behind one interface

| | syntax index | language server |
|---|---|---|
| where | everywhere: web interface, chat apps, CLI, editor | where the tools run on your machine only (`neo acp`, `neo --tools local`) |
| languages | Rust, Python, JavaScript, TypeScript, Go, Java, C, C++, C#, Ruby, PHP | Rust (rust-analyzer) |
| matches | names | what the names mean |
| diagnostics | syntax errors | what rust-analyzer finds without building, one file at a time |
| runs code of the repository | never | it can |
| needs | nothing | rust-analyzer and a `Cargo.toml` |

With `language_server: true`, the server is asked first. The index answers instead, and the answer says why, when
the server is missing, fails, takes more than 60 seconds, finds nothing, or could not read the whole project
(asked for references, it would then silently miss some).

## The syntax index

Built with [tree-sitter](https://tree-sitter.github.io/) on the first call of a folder, kept in memory, and
brought up to date at every call: only the files whose date or size changed are parsed again.

It knows names, not types: two methods called `new` are one name to it. Check the line before relying on it.
`callers` and `callees` are that kind of call graph, one step at a time: a call made through a value, a trait or
inside a macro body can be missed. The language server resolves them (its call hierarchy).
`diagnostics` does not check types, imports or borrowing: run the compiler and the tests for that.

It looks at the same places as the file tools, and no further:

- only inside the folder; symbolic links are not followed; a folder of the host keeps its refusals;
- `.gitignore` and `.ignore` are honoured; `.git`, `node_modules` and cargo target folders are skipped;
- credential files are not read;
- at most 20 000 files and 96 MB of code, files of 1 MB at most; an answer says when it was cut.

Nothing leaves the machine.

## The language server

Turn `language_server` on **only for repositories you trust**: rust-analyzer runs cargo and the toolchain the
folder names, and a repository can make them run its own programs. So it is **confined** (Linux): it reads the
folder, the system and the toolchains, writes only a temporary folder of its own, and has no network.

Where that
cannot be done, it is not started and the index answers; `language_server_unsandboxed: true` runs it as you
instead. Ubuntu 23.10 and later restrict user namespaces by default, so it is not started there unless an
administrator allows them (`kernel.apparmor_restrict_unprivileged_userns=0`).

neo also lowers what it runs:

- build scripts, procedural macros, `cargo check` and cache priming are off;
- cargo is offline (`CARGO_NET_OFFLINE`), so run `cargo fetch` once for references across crates;
- the server does not receive your environment (API keys), only `PATH`, `HOME`, the locale and the Rust folders;
- it is looked up in the absolute folders of `PATH` only;
- places outside the folder (standard library, dependencies) are counted, not shown.

Install it with `rustup component add rust-analyzer`. It is used where the tools run on your machine instead of
in the tool daemon: `neo acp` in an editor (`--tools editor`, or when `tools.enabled` is off), and `neo --tools local`
in the terminal. The daemon, which serves the web interface, the chat apps and the CLI, only has the syntax index.

With build scripts and macros off, some generated code is unknown to it, and it can list fewer uses than there
are: check `references` against the index or a search when that matters.

## Measured against search

On the neo repository (about 400 source files), release build, 2026-12:

| question | `code_intel` (index) | `search_files` |
|---|---|---|
| first call of the folder | 4 s (builds the index) | – |
| later check for changes | 11–19 ms | – |
| where is it defined | 12–13 ms | 86–90 ms, needs a pattern for each kind of item |
| where is it used, rare name | 25–42 ms; 7 and 4 places | 81–84 ms; 11 and 7 lines, comments and strings included |
| where is it used, common name (`lock`, `ToolCtx`) | 92–160 ms; stops at 100 places | 82–84 ms; up to 200 lines |

rust-analyzer on the same repository: 5 to 15 s for the first answer, then about 15 ms for a definition and 3 s
for references; it listed 4 of the 7 mentions the index found (three were in test assertions).

These are times of one machine. Run them on yours:

```bash
cargo test --release -p neo-tools --test intel -- --ignored --nocapture
```

What a model gains from the tool depends on the model and the task: compare with and without it with a
[benchmark](benchmarks.md) (`tools.code_intel.enabled` is kept in its isolated runs, and a configuration can
remove the tool with `without_tools: [code_intel]`). With the tool enabled in your configuration, run your own
cases twice, on the same model:

```yaml
configs:
  - name: baseline          # without the tool: what the others are compared to
    model: fast
    without_tools: [code_intel]
  - name: code-intel
    model: fast
```

The report then gives, for each, the cases passed, the tool calls, the tokens and the duration.

## Options that were considered

| option | license | used | why |
|---|---|---|---|
| tree-sitter and its grammars | MIT | yes | already in neo (outline of `read_file`), many languages, tolerates broken files, no build |
| `ignore` | Unlicense or MIT | yes | already used by the search of the CLI |
| rust-analyzer as a program, over LSP | MIT or Apache-2.0 | yes, opt-in | real name resolution; installed by the user, not shipped; the small client is in neo |
| `ra_ap_*` (rust-analyzer as a library) | MIT or Apache-2.0 | no | unstable API published weekly, long builds, same need to read the toolchain |
| `lsp-types`, `async-lsp` | MIT; MIT or Apache-2.0 | no | a few requests do not justify them |
| `syn` | MIT or Apache-2.0 | no | Rust only, rejects files that do not parse |
| stack-graphs | MIT or Apache-2.0 | no | few languages, rules to maintain per language |

Platforms: the tool daemon is Linux; the editor tools are offered on Linux and macOS. The index builds
with a C compiler (the grammars); the language server is whatever the machine has.

Another language server plugs in behind the same interface (`Backend` in `crates/tools/src/intel/`): a program, its
settings and the folders it applies to.
