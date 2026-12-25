# Shortened command output

A test run or a build can print thousands of lines when the agent only needs the failures. neo hands the agent a shortened output, which spends fewer tokens.

The work is done by [rtk](https://github.com/rtk-ai/rtk), which comes with neo (archive, container images). There is nothing to install.

## What is shortened

| Shortened | Left as it is |
|---|---|
| tests and builds (`cargo`, `npm`, `pytest`, `go`, `make`, `mvn`…) | `cat`, `head`, `tail`, `ls`, `find`, `wc` |
| `git status`, `git log`, `git pull` | `git diff`, `git show`, `git add`, `git commit`, `git push` |
| `grep`, `docker`, package managers, linters | `curl`, `psql`, `kubectl`, `aws` |

The exit code is that of the original command. Whatever rtk does not know, or cannot follow (a redirect, `$(…)`), runs as it was written.

As an example, the log of a failing `cargo test` goes from 494 KB to 21 KB, with the failures first. For `make`, only the end of the log is kept: the agent reads the full output again when the error came earlier.

These stay whole: background commands, the scripts of `execute_code`, hooks, scheduled tasks, and neo's own git.

## Reading the full output

A shortened output ends with a line such as `full output: rtk recall c020cd724bf8e0ee`. The agent runs that command by itself when it needs the rest, without an approval card: it only reads again what the command already printed.

To get everything straight away, ask the agent to prefix the command with `RTK_DISABLED=1`.

Full outputs stay on the server, in `~/.local/share/rtk` of the folder where the profile's commands run: 50 at most, for two days. Like any output, they may contain secrets.

## Approval and privacy

- The approval card shows the command as the agent wrote it, and the approval comes first.
- The shortened command runs in the same isolation as the original.
- rtk sends nothing: its telemetry is off. neo never downloads it; its version and checksum are fixed when neo is packaged.

## Turning it off

In **Settings → Configuration → Tools and execution → Advanced**, switch off **Shortened command output**, or in `config.yaml`:

```yaml
tools:
  shell:
    compact_output: false
```

Then restart the server: `sudo systemctl restart neo`.

## Good to know

- Some commands show nothing until they end: rtk reads the whole output before it sums it up. If such a command hits its time limit, only part of its output may be left.
- rtk is on Linux servers only, where the [tool daemon](isolated-tools.md) runs. Elsewhere the setting has no effect.
