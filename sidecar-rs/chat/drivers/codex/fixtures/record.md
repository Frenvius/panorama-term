# Codex fixture recordings

Real `codex app-server` JSON-RPC sessions captured over stdio, using the same handshake
the driver performs (`sidecar-rs/chat/drivers/codex/src/runtime.rs`).

## Prerequisites

- `codex` CLI installed and authenticated.
- Node.js 18+.
- A scratch directory for the recorded session.

## Record

```
node sidecar-rs/chat/drivers/codex/fixtures/record.mjs <work-dir> <out-dir>
```

The script spawns `codex app-server`, runs `initialize` / `initialized` / `thread/start` /
`turn/start`, records every stdout line, and stops at `turn/completed`.

The script never sends `/model`, `/effort` or `/config`. It pins the model,
`approvalPolicy: never` and `sandbox: danger-full-access` so no approval prompt blocks the
recording, and each scenario is a single short prompt.

## Scenarios

| File | Prompt |
|---|---|
| `text.jsonl` | plain answer, no tools |
| `command.jsonl` | one command execution and its output delta |
| `file-change.jsonl` | `apply_patch` file change with a diff |
| `web-search.jsonl` | web search item |

## Sanitization

`record.mjs` rewrites every line before writing it:

- the user home directory (both `\` and `/` forms) becomes `/home/user`;
- any `<drive>:\Users\<name>` or `/Users/<name>` prefix becomes `/home/user`;
- a `<drive>--Users-<name>-...` cwd slug becomes `home-user-work`;
- the computer name becomes `user-machine`;
- keys that can carry account data (`email`, `account_id`, `api_key`, `token`,
  `authorization`, `installation_id`, `server_name`, `codexHome`, ...) are nulled.

Notifications that carry local MCP, hook or plugin setup and carry no translator signal are
dropped: `mcpServer/*`, `hook/*`, `configWarning`, `warning`,
`remoteControl/status/changed`, `skills/changed`.

Session ids, model names and timestamps are kept: they are not personal data and the
translator reads them.

## Not recorded

`turn/plan/updated` never appears in a recording: this codex build exposes no plan tool, so
the notification cannot be produced. `synthetic-plan-turn.jsonl` is hand-built from the
generated protocol types (`codex app-server generate-ts`, `v2/TurnPlanUpdatedNotification`
and `v2/TurnPlanStep`) and is named accordingly.