# Chat sessions

## Plan mode, questions, queue and steer

### Plan mode

The wire permission mode `plan` exists alongside `ask`, `acceptEdits`, `auto` and `bypass`.

- **Claude**: the driver spawns the CLI with `--permission-mode plan` and switches live mid-session with a `set_permission_mode` control request (`{"mode": "plan"}`).
- **Codex**: unsupported. The installed app-server protocol (v0.177.3) has no collaboration-mode field in any client request (`thread/start`, `turn/start` params were checked), so there is no way to ask for plan mode. The catalog omits `plan` from Codex `permissionModes`.
- **ACP**: at `session/new` the driver picks the advertised mode id equal to `plan`, falling back to any id containing `plan` (agy advertises `plan`). If the agent advertises no plan mode, the turn fails with an error event instead of running in another mode.

The catalog payload exposes `permissionModes` per provider: Claude `["ask", "accept_edits", "auto", "bypass", "plan"]`, Codex `["ask", "accept_edits", "auto", "bypass"]`, Antigravity `["ask", "accept_edits", "auto", "bypass", "plan"]`.

### Leaving plan mode (ExitPlanMode)

Claude's `ExitPlanMode` arrives as a `can_use_tool` control request. The `permission` client frame carries optional `mode` (the next permission mode to switch to) and optional `message`:

- Allow with `mode`: the driver answers the control request, then sends a `set_permission_mode` control request with the picked mode.
- Deny: `message` is passed as the deny reason. This applies to every permission deny, not just plan exits.

Codex and ACP approval responses have no message field in those protocols, so deny messages are dropped for those providers; plan handling there is per-turn mode switching only.

### Structured questions

Claude's `AskUserQuestion` arrives as `can_use_tool` with input `{questions: [{question, header, options: [{label, description}], multiSelect}]}`. The driver emits a persisted `question_requested {request_id, questions}` event instead of `permission_requested`.

- The client answers with `answer {requestId, answers}`, where `answers` maps question text to chosen labels or free text.
- The driver responds with `control_response` allow and `updatedInput` = the original input plus `answers` as a JSON object of question text to string arrays. A live probe confirmed the CLI accepts both string and array values and joins multi-select answers with commas in the tool result.
- Codex maps the app-server `item/tool/requestUserInput` request to the same `question_requested` event; the response is `{result: {answers: {questionId: {answers: [string]}}}}`.
- `question_resolved {request_id}` is emitted when a question is answered or cancelled; an interrupt cancels all pending questions.

### Editable queue

Prompts sent while a turn is busy are queued. Each queued prompt has an id (`q1`, `q2`, ...). Snapshot and session frames carry `queue: [{id, text, images}]` plus the `queued` count for compatibility.

Client frames:

- `queue_remove {id}` drops a queued prompt.
- `queue_edit {id, text}` rewrites the queued prompt text.
- `queue_steer {id}` pulls a queued prompt out and steers it into the running turn.

The updated queue is broadcast on every change.

### Steer

The client frame `steer {text, images}` is valid only while a turn is running; otherwise it behaves like `send`. The steered text is emitted as a `user_message` event so the log shows it.

Per-provider routing (catalog field `steer: "native" | "interrupt"`):

- **Claude**: native. Probe observation with the real CLI (`claude -p --input-format stream-json --output-format stream-json --verbose --permission-mode bypassPermissions`, haiku-class model): a first prompt started a `sleep 12` Bash tool call; at +3.0s a second user message was written to stdin mid-turn and the write succeeded with no error (`STEER written to stdin mid-turn: ok`); the running turn consumed it and the single final assistant text at +22.7s contained both the original reply (`PING`) and the steered word (`PONG`), followed by one `result` event (`num_turns=2`, because the CLI counted the two user messages). No interrupt was needed, so mid-turn stdin injection is used directly.
- **Codex**: app-server `turn/steer` with `params {threadId, input, expectedTurnId}`. If no turn is in flight, the message is queued or sent as a normal `turn/start`.
- **ACP**: no native steer. The driver sends a `session/cancel` notification and queues the steered text as the next `session/prompt`.