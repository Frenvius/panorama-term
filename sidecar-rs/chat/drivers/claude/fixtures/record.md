# Claude fixture recordings

Real `claude` CLI sessions captured with the same stream-json flags the driver uses
(`sidecar-rs/chat/drivers/claude/src/lib.rs`, `claude_args`).

## Prerequisites

- `claude` CLI installed and authenticated.
- Node.js 18+.
- A scratch directory for the recorded session (the CLI writes files there).

## Record

```
node sidecar-rs/chat/drivers/claude/fixtures/record.mjs <work-dir> <out-dir>
```

`<work-dir>` must be writable; the script creates `notes.txt` and `pixel.png` there.
`<out-dir>` receives one `.jsonl` file per scenario.

The script never sends `/model`, `/effort` or `/config`. It runs with
`--model haiku --permission-mode bypassPermissions` so no permission prompt blocks the
recording, and each scenario is a single short prompt.

## Scenarios

| File | Prompt |
|---|---|
| `plain.jsonl` | plain answer, no tools |
| `bash.jsonl` | one `Bash` tool call and its `tool_result` |
| `edit.jsonl` | `Read` then `Edit` of `notes.txt` |
| `failing.jsonl` | `Read` of a missing file, `tool_result` with `is_error: true` |
| `image.jsonl` | `Read` of an image, `tool_result` with array content |
| `interrupt.jsonl` | turn interrupted with a `control_request` mid-command |

The interrupt recording ends before the model emits the long `Bash` call, so it carries the
interrupt marker and the `error_during_execution` result rather than an in-flight tool call.

## Sanitization

`record.mjs` rewrites every line before writing it:

- the user home directory (both `\` and `/` forms) becomes `/home/user`;
- any `<drive>:\Users\<name>` or `/Users/<name>` prefix becomes `/home/user`;
- a `<drive>--Users-<name>-...` cwd slug becomes `home-user-work`;
- the computer name becomes `user-machine`;
- keys that can carry account data (`email`, `account_id`, `api_key`, `token`,
  `authorization`, `installation_id`, `server_name`, `messaging_socket_path`,
  `memory_paths`, ...) are nulled;
- the local skill, agent, plugin and slash-command inventory
  (`slash_commands`, `terminal_slash_commands`, `skills`, `agents`, `plugins`,
  `additional_directories`) is emptied: it is personal setup, not provider output.

Session ids, model names and timestamps are kept: they are not personal data and the
translator reads them.

## Not recorded

`TodoWrite` is not in the tool list this CLI build exposes (`system/init` `tools`), and no
recording triggered a compaction, an MCP server or a web search. Those cases are covered by
`synthetic-todo.jsonl` (TodoWrite) and `synthetic-events.jsonl` (ExitPlanMode, compact
boundary, `mcp__` tool, WebSearch), hand-built from the stream-json shape the translator
consumes and named accordingly.