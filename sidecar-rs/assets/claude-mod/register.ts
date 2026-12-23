import type { AgentInfo, BackgroundTaskSummary, EngineInterface, PermissionRequestDecision, Register, TurnStepChunk } from 'claude-code'

const DESC_MAX = 160
const EFFORT_LEVELS = ['low', 'medium', 'high', 'xhigh', 'max']
const COMMAND_DIALOG_MS = 500
const LIVE_FLUSH_MS = 100
const LIVE_TEXT_MAX = 16000
const AGENT_SETTLE_MS = 1500
const AGENT_RECHECK_MS = 300
const ACTIVE_AGENT = new Set(['pending', 'running', 'waiting'])
const VIEW_COMMAND = 'panorama-view'
const SHELL_OUTPUT_RE = /Output is being written to: (.+?\.output)/

type LivePhase = 'idle' | 'thinking' | 'text' | 'tool'
type LiveState = { seq: number; turnId: string; phase: LivePhase; text: string; tool?: string }

let live: LiveState = { seq: 0, turnId: '', phase: 'idle', text: '' }
let liveBlock = -1
let liveFlushPending = false

let lastTurns = 0
let contextStale = false
const askedTools = new Set<string>()
let toolDialog = false
let commandDialog = false
let elicitDialog = false
let mainTurn = false
let postChain: Promise<void> = Promise.resolve()
const subagentStart = new Map<string, number>()
const subagentTool = new Map<string, string>()
// What each running subagent did last (tool and its main argument), newest last, for the tasks tile.
const ACTIVITY_MAX = 6
const subagentActivity = new Map<string, string[]>()
// Tasks that ended keep their last row and how they ended (completed, failed, killed), newest last, so the app
// lists one that started and ended between two of its reads, and a client that connects later sees them.
// As many as the app keeps; ended commands are clipped, so the report stays well under the sidecar's post limit.
const ENDED_MAX = 30
const ENDED_COMMAND_MAX = 1000
type AgentRow = Record<string, unknown> & { id: string }
// The last row of each running subagent.
const agentRows = new Map<string, AgentRow>()
const endedAgents = new Map<string, AgentRow & { status: string }>()
const AGENT_ENDS = new Set(['completed', 'failed', 'killed'])
let lastSubagents = '[]'
let lastView: string | undefined
let lastCompaction = ''

type ShellRow = { id: string; command: string; description?: string; outputFile?: string; startedAt: number; monitor?: true }
// Background shells and monitors by task id. A call moved to the background keeps its row and id.
const shells = new Map<string, ShellRow>()
let lastShells = '[]'
// Other agent CLIs the model runs in the foreground (`codex exec ...`), by tool_use_id; listed with the shells.
// Only a command in command position counts, so `grep codex` is not one. Same pattern as the app's `cliOf`.
const CLI_RE =
  /(?:^|[;&|(]|\b(?:exec|npx|env|nohup|sudo|timeout\s+\S+)\b)\s*(?:\w+=\S*\s+)*(?:["'][^"']*[/\\]|["']|[^\s"';&|()]*[/\\])?(codex|gemini|agy|antigravity|opencode|kimi|cursor-agent|aider)(?:\.exe|\.cmd|\.ps1)?["']?(?=\s|$)/i
const calls = new Map<string, ShellRow>()
// Ended shells, monitors and calls, by the same ids.
const endedShells = new Map<string, ShellRow & { status: string }>()

const dialogOpen = () => toolDialog || commandDialog || elicitDialog

type ToolRow = { tool_use_id?: string; isRunning: boolean; isErrored: boolean; isInterrupted: boolean; output?: unknown }

const isSettled = (row: ToolRow) => row.isRunning || row.isErrored || row.isInterrupted || row.output !== undefined

async function syncTurns($: EngineInterface) {
  lastTurns = await $.session.turns()
}

async function sidecarUrl($: EngineInterface, path: string) {
  const tileId = await $.env.get('PANORAMA_TILE_ID')
  if (!tileId) return undefined
  const port = (await $.env.get('PANORAMA_SIDECAR_PORT')) ?? '9777'
  const sep = path.includes('?') ? '&' : '?'
  return `http://127.0.0.1:${port}${path}${sep}tileId=${encodeURIComponent(tileId)}`
}

function post($: EngineInterface, state: Record<string, unknown>) {
  const sent = postChain.then(() => sendStatus($, state))
  postChain = sent.catch(() => {})
  return sent
}

async function sendStatus($: EngineInterface, state: Record<string, unknown>) {
  const tileId = await $.env.get('PANORAMA_TILE_ID')
  if (!tileId) return
  const port = (await $.env.get('PANORAMA_SIDECAR_PORT')) ?? '9777'
  try {
    await $.http.fetch(`http://127.0.0.1:${port}/agent-status`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ source: 'mod', agent: 'claude', tileId, sessionId: await $.session.id(), ...state }),
    })
  } catch (err) {
    $.ui.log(`panorama: post failed: ${String(err)}`, { to: 'debug' })
  }
}

async function forwardHook($: EngineInterface, event: string, input: unknown) {
  const url = await sidecarUrl($, `/agent-hook?event=${event}`)
  if (!url) return ''
  try {
    const res = await $.http.fetch(url, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(input),
    })
    return res.ok ? res.text : ''
  } catch (err) {
    $.ui.log(`panorama: ${event} hook failed: ${String(err)}`, { to: 'debug' })
    return ''
  }
}

async function remoteDecision($: EngineInterface, promptId: string) {
  const url = await sidecarUrl($, `/agent-answer?promptId=${encodeURIComponent(promptId)}`)
  if (!url) return undefined
  try {
    for (;;) {
      const res = await $.http.fetch(url)
      if (!res.ok || !res.text) return undefined
      if (res.text !== 'pending') return JSON.parse(res.text) as PermissionRequestDecision
    }
  } catch (err) {
    $.ui.log(`panorama: remote answer failed: ${String(err)}`, { to: 'debug' })
    return undefined
  }
}

async function sendLive($: EngineInterface) {
  const tileId = await $.env.get('PANORAMA_TILE_ID')
  if (!tileId) return
  const port = (await $.env.get('PANORAMA_SIDECAR_PORT')) ?? '9777'
  const text = live.text.length > LIVE_TEXT_MAX ? live.text.slice(-LIVE_TEXT_MAX) : live.text
  try {
    await $.http.fetch(`http://127.0.0.1:${port}/agent-live`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ tileId, ...live, text }),
    })
  } catch (err) {
    $.ui.log(`panorama: live post failed: ${String(err)}`, { to: 'debug' })
  }
}

function scheduleLive($: EngineInterface) {
  if (liveFlushPending) return
  liveFlushPending = true
  void $.clock.after(LIVE_FLUSH_MS, () => {
    liveFlushPending = false
    void sendLive($)
  })
}

function setLivePhase($: EngineInterface, turnId: string, phase: LivePhase, tool?: string) {
  live = { seq: live.seq + 1, turnId, phase, text: '', tool }
  void sendLive($)
}

function trackLive($: EngineInterface, turnId: string, chunk: TurnStepChunk) {
  if (chunk.kind !== 'text' && chunk.kind !== 'thinking' && chunk.kind !== 'tool') return
  if (chunk.index !== liveBlock || chunk.kind !== live.phase) {
    liveBlock = chunk.index
    setLivePhase($, turnId, chunk.kind, chunk.kind === 'tool' ? chunk.name : undefined)
  }
  if (chunk.kind === 'tool' || !chunk.text) return
  live = { ...live, seq: live.seq + 1, text: live.text + chunk.text }
  scheduleLive($)
}

async function settleTool($: EngineInterface, id: string | undefined) {
  if (!id || !askedTools.delete(id) || !toolDialog || askedTools.size) return
  toolDialog = false
  await post($, { status: 'busy', dialog: dialogOpen() })
}

// Undefined when the list failed: a failed read says nothing about which subagents ended.
async function listAgents($: EngineInterface): Promise<AgentInfo[] | undefined> {
  try {
    return await $.agent.list()
  } catch (err) {
    $.ui.log(`panorama: agent list failed: ${String(err)}`, { to: 'debug' })
    return undefined
  }
}

// A subagent that handed back waits to be resumed (`waiting`) though its task already ended.
const isActive = (a: AgentInfo) => ACTIVE_AGENT.has(a.status) && !AGENT_ENDS.has(a.taskStatus)

async function agentsActive($: EngineInterface, except?: string) {
  return (await listAgents($))?.some(a => a.id !== except && isActive(a)) ?? false
}

function recordEnd<T>(ended: Map<string, T>, key: string, row: T) {
  ended.delete(key)
  ended.set(key, row)
  if (ended.size > ENDED_MAX) ended.delete(ended.keys().next().value!)
}

async function reportSubagents($: EngineInterface) {
  const now = Date.now()
  const all = await listAgents($)
  if (!all) return
  const agents = all.filter(isActive)
  for (const a of agents) if (!subagentStart.has(a.id)) subagentStart.set(a.id, now)
  for (const [id, row] of [...agentRows]) {
    if (agents.some(a => a.id === id)) continue
    const status = all.find(a => a.id === id)?.taskStatus
    recordEnd(endedAgents, id, { ...row, status: status && AGENT_ENDS.has(status) ? status : 'completed' })
    agentRows.delete(id)
    subagentStart.delete(id)
    subagentTool.delete(id)
    subagentActivity.delete(id)
  }
  const rows = agents.map(a => ({
    id: a.id,
    type: a.type,
    description: a.description,
    status: a.status,
    tool: subagentTool.get(a.id),
    startedAt: subagentStart.get(a.id),
    label: a.label && a.label !== a.description ? a.label.slice(0, DESC_MAX * 4) : undefined,
    model: a.model,
    tokens: a.tokenCount,
    activity: subagentActivity.get(a.id),
  }))
  for (const row of rows) agentRows.set(row.id, row)
  const ended = [...endedAgents.values()]
  const key = JSON.stringify([rows, ended])
  if (key === lastSubagents) return
  lastSubagents = key
  await post($, { subagents: rows, endedAgents: ended })
}

const SUMMARY_KEYS = ['command', 'file_path', 'path', 'pattern', 'url', 'query', 'description', 'prompt']

// One line for what a tool call does: the tool and its main argument.
function toolSummary(input: Record<string, unknown>) {
  const arg = SUMMARY_KEYS.map(k => input[k]).find(v => typeof v === 'string' && v)
  const text = String(input.tool) + (typeof arg === 'string' ? `: ${arg.split('\n')[0]}` : '')
  return text.length > DESC_MAX ? `${text.slice(0, DESC_MAX - 1)}…` : text
}

function pushActivity(agentId: string, line: string) {
  const list = [...(subagentActivity.get(agentId) ?? []), line].slice(-ACTIVITY_MAX)
  subagentActivity.set(agentId, list)
}

function trackCall(input: Record<string, unknown>) {
  const id = input.tool_use_id
  const command = input.command
  if (input.tool !== 'Bash' || input.run_in_background || typeof id !== 'string' || typeof command !== 'string') return undefined
  if (!CLI_RE.test(command)) return undefined
  calls.set(id, {
    id,
    command,
    description: typeof input.description === 'string' ? input.description : undefined,
    startedAt: Date.now(),
  })
  return id
}

async function reportShells($: EngineInterface) {
  for (const [id, s] of shells) if (s.monitor && !s.outputFile) s.outputFile = siblingOutput(id)
  const rows = [...shells.values(), ...calls.values()]
  const ended = [...endedShells.values()]
  const key = JSON.stringify([rows, ended])
  if (key === lastShells) return
  lastShells = key
  await post($, { shells: rows, endedShells: ended })
}

// Moves a tracked shell, monitor or call to the ended ones. A later report of how it ended updates it;
// one without a status only ends a task still running.
function endShell(key: string, status?: string) {
  const ended = endedShells.get(key)
  const row = shells.get(key) ?? calls.get(key) ?? (status ? ended : undefined)
  const next = status ?? 'completed'
  if (!row || ended?.status === next) return false
  shells.delete(key)
  calls.delete(key)
  recordEnd(endedShells, key, { ...row, command: row.command.slice(0, ENDED_COMMAND_MAX), status: next })
  return true
}

// A monitor's result names no file; its output sits beside the shells' in the session's tasks folder,
// which the first shell that names its file reveals.
function siblingOutput(id: string) {
  const known = [...shells.values(), ...endedShells.values()].find(s => s.outputFile && !s.monitor)?.outputFile
  const cut = known ? Math.max(known.lastIndexOf('/'), known.lastIndexOf('\\')) : -1
  return known ? `${known.slice(0, cut + 1)}${id}.output` : undefined
}

function trackShell(
  e: { tool: unknown; command?: unknown; description?: unknown; ws?: { url?: unknown } },
  result: { result?: unknown; text?: string },
  call?: string,
) {
  if (e.tool !== 'Bash' && e.tool !== 'Monitor') return false
  const record = result.result as { backgroundTaskId?: unknown; taskId?: unknown } | undefined
  const id = e.tool === 'Bash' ? record?.backgroundTaskId : record?.taskId
  if (typeof id !== 'string' || shells.has(id)) return false
  const moved = call ? calls.get(call) : undefined
  calls.delete(call ?? '')
  shells.set(id, {
    ...moved,
    id: moved?.id ?? id,
    command: String(e.command ?? e.ws?.url ?? ''),
    description: typeof e.description === 'string' ? e.description : undefined,
    outputFile: result.text?.match(SHELL_OUTPUT_RE)?.[1] ?? (e.tool === 'Monitor' ? siblingOutput(id) : undefined),
    startedAt: moved?.startedAt ?? Date.now(),
    monitor: e.tool === 'Monitor' || undefined,
  })
  return true
}

async function dropEndedShells($: EngineInterface, inFlight: BackgroundTaskSummary[] | undefined) {
  if (!inFlight) return
  const live = new Set(inFlight.filter(t => t.type === 'shell' || t.type === 'monitor').map(t => t.id))
  for (const id of [...shells.keys()]) if (!live.has(id)) endShell(id)
  await reportShells($)
}

async function settleAgents($: EngineInterface, finished: string) {
  await reportSubagents($)
  if (mainTurn || (await agentsActive($, finished))) return
  await post($, { status: 'idle', dialog: dialogOpen() })
}

async function closeCommandDialog($: EngineInterface) {
  if (!commandDialog) return
  commandDialog = false
  await post($, { dialog: dialogOpen() })
}

async function reportStatus($: EngineInterface, extra: Record<string, unknown> = {}) {
  const { context, cost, rateLimits } = await $.session.usage()
  const rate = (kind: string) => rateLimits.find(r => r.kind === kind)?.percentUsed
  const fill = contextStale ? {} : { contextTokens: context.tokens, contextPercent: context.percent }
  await post($, {
    model: await $.session.model(),
    ...fill,
    contextWindow: context.window,
    costUsd: cost?.usd,
    rateFiveHour: rate('five_hour'),
    rateSevenDay: rate('seven_day'),
    rateLimits,
    ...extra,
  })
}

async function reportCompaction($: EngineInterface) {
  const { breakdown } = (await $.session.usage({ breakdown: 'summary' })).context
  if (!breakdown) return
  const figures = {
    compactWindow: breakdown.rawMaxTokens,
    compactAt: breakdown.isAutoCompactEnabled ? (breakdown.autoCompactThreshold ?? 0) : 0,
  }
  const key = JSON.stringify(figures)
  if (key === lastCompaction) return
  lastCompaction = key
  await post($, figures)
}

async function configuredEffort($: EngineInterface) {
  const model = await $.session.model()
  const perModel = (await $.settings.read({ key: 'modelSettings' })) as Record<string, { effortLevel?: string }> | undefined
  const level = perModel?.[model]?.effortLevel ?? ((await $.settings.read({ key: 'effortLevel' })) as string | undefined)
  return level && EFFORT_LEVELS.includes(level) ? level : undefined
}

async function reportSessionReset($: EngineInterface, source: string, resumedTokens: number | undefined) {
  contextStale = true
  const tokens = source === 'resume' || source === 'fork' ? resumedTokens : 0
  const { context } = await $.session.usage()
  const fill =
    tokens === undefined
      ? {}
      : { contextTokens: tokens, contextPercent: context.window ? Math.round((tokens / context.window) * 100) : 0 }
  await post($, { sessionReset: source, ...fill })
}

type CatalogEntry = {
  id: string
  name: string
  section?: string
  fast_mode?: unknown
  notice?: { text?: string | null }
  runtime?: { max_input_tokens?: number; effort_levels?: string[]; default_effort?: string }
}

async function readModelCatalog($: EngineInterface) {
  const home = (await $.env.get('CLAUDE_CONFIG_DIR')) ?? `${(await $.env.get('USERPROFILE')) ?? (await $.env.get('HOME'))}/.claude`
  const dir = `${home}/cache/model-catalog`
  try {
    const newest = (await $.fs.list(dir))
      .filter(f => f.name.endsWith('-cc.json'))
      .sort((a, b) => b.mtimeMs - a.mtimeMs)[0]
    if (!newest) return undefined
    const doc = JSON.parse(String(await $.fs.read(`${dir}/${newest.name}`)))
    const models: CatalogEntry[] = doc?.catalog?.config?.models ?? []
    return models.map(m => ({
      id: m.id,
      name: m.name,
      section: m.section === 'main' ? 'main' : 'more',
      contextWindow: m.runtime?.max_input_tokens,
      efforts: m.runtime?.effort_levels ?? [],
      defaultEffort: m.runtime?.default_effort,
      fast: Boolean(m.fast_mode),
      notice: m.notice?.text ?? undefined,
    }))
  } catch (err) {
    $.ui.log(`panorama: model catalog unreadable: ${String(err)}`, { to: 'debug' })
    return undefined
  }
}

async function reportCatalog($: EngineInterface) {
  const commands = (await $.command.list()).map(c => ({
    name: `/${c.name}`,
    desc: (c.description ?? '').slice(0, DESC_MAX),
    source: c.source,
  }))
  const config = await $.config.list()
  const row = (key: string) => config.find(r => r.key === key)
  await post($, {
    commands,
    commandArgs: { '/output-style': row('outputStyle')?.options ?? [] },
    modelOptions: row('model')?.options,
    modelCatalog: await readModelCatalog($),
    thinking: row('thinking')?.value,
    outputStyle: row('outputStyle')?.value,
  })
}

export const register: Register = (on) => {
  on('session.start', async ($, e, next) => {
    const started = await next(e)
    await syncTurns($)
    await reportCatalog($)
    lastSubagents = '[]'
    lastView = ''
    lastCompaction = ''
    shells.clear()
    endedShells.clear()
    calls.clear()
    subagentActivity.clear()
    agentRows.clear()
    endedAgents.clear()
    lastShells = '[]'
    if (await $.env.get('PANORAMA_TILE_ID')) {
      await $.command.register({
        name: VIEW_COMMAND,
        description: "Show a subagent's transcript, or the main one without an id",
        argumentHint: '[agentId]',
        immediate: true,
      })
    }
    await reportStatus($, { status: 'idle', dialog: false, subagents: [], shells: [], viewing: '', effort: await configuredEffort($) })
    await reportCompaction($)
    return started
  })

  on('command.run', { command: 'tui' }, async ($, e, next) => {
    if (!(await $.env.get('PANORAMA_TILE_ID'))) return next(e)
    return { text: 'Panorama keeps Claude Code on the fullscreen renderer.' }
  })

  on('command.run', { command: VIEW_COMMAND }, async ($, e) => {
    const agentId = e.args.trim()
    const shown = await $.ui.view(agentId ? { agentId } : {})
    if (shown.deny) return { text: `Panorama: ${shown.deny}` }
    lastView = agentId
    await post($, { viewing: agentId })
    return {}
  })

  on('ui.render', { component: 'AbovePrompt' }, ($, e, next) => {
    const viewing = e.props.view.agentId ?? ''
    if (viewing !== lastView) {
      lastView = viewing
      void post($, { viewing })
    }
    return next(e)
  })

  on('ui.render', { component: 'UserMessage' }, ($, e, next) => {
    const { id, status } = e.props.task ?? {}
    if (id && endShell(id, status)) void reportShells($)
    return next(e)
  })

  on('command.run', async ($, e, next) => {
    if (e.origin.kind !== 'plugin' && e.command !== 'compact') {
      commandDialog = true
      void $.clock.after(COMMAND_DIALOG_MS, () => {
        if (commandDialog) void post($, { dialog: true })
      })
    }
    const result = await next(e)
    await syncTurns($)
    const level = e.args.trim().toLowerCase()
    if (e.command === 'effort' && EFFORT_LEVELS.includes(level)) await post($, { effort: level })
    await reportCatalog($)
    await reportStatus($)
    await reportCompaction($)
    return result
  })

  on('agent.spawn', async ($, e, next) => {
    const spawned = await next(e)
    await reportSubagents($)
    return spawned
  })

  on('turn.start', async ($, e, next) => {
    if (e.agentId !== undefined) {
      void reportSubagents($)
      return next(e)
    }
    mainTurn = true
    commandDialog = false
    await post($, { status: 'busy', suggestion: '', dialog: dialogOpen() })
    return next(e)
  })

  on('session.compact', async ($, e, next) => {
    await closeCommandDialog($)
    if (e.trigger === 'manual' || e.trigger === 'auto') {
      await post($, { compacting: true })
      try {
        return await next(e)
      } finally {
        await post($, { compacting: false })
      }
    }
    return next(e)
  })

  on('ui.render', { component: 'PromptHint' }, ($, e, next) => {
    if (commandDialog && !e.props.isWorking) void closeCommandDialog($)
    return next(e)
  })

  on('ui.render', { component: 'ToolUse' }, ($, e, next) => {
    if (askedTools.size && isSettled(e.props)) void settleTool($, e.props.tool_use_id)
    return next(e)
  })

  on('ui.render', { component: 'ToolGroup' }, ($, e, next) => {
    if (askedTools.size) for (const call of e.props.calls) if (isSettled(call)) void settleTool($, call.tool_use_id)
    return next(e)
  })

  on('tool.check', async ($, e, next) => {
    const verdict = await next(e)
    if (verdict.decision === 'ask' && e.tool_use_id) askedTools.add(e.tool_use_id)
    return verdict
  })

  on('prompt.suggest', async ($, e, next) => {
    const result = await next(e)
    if (result.isShown) await post($, { suggestion: e.text })
    return result
  })

  on('turn.step', async function* ($, e, next) {
    if (e.agentId !== undefined) return yield* next(e)
    const stream = next(e)
    try {
      for await (const chunk of stream) {
        trackLive($, e.turnId, chunk)
        yield chunk
      }
    } finally {
      liveBlock = -1
      setLivePhase($, e.turnId, 'idle')
    }
    const result = await stream.result
    contextStale = false
    await reportStatus($, typeof e.effort === 'string' ? { effort: e.effort } : {})
    return result
  })

  on('turn.complete', async ($, e, next) => {
    const done = await next(e)
    await syncTurns($)
    if (e.agentId !== undefined) {
      const finished = e.agentId
      void reportSubagents($)
      void $.clock.after(AGENT_RECHECK_MS, () => void reportSubagents($))
      void $.clock.after(AGENT_SETTLE_MS, () => void settleAgents($, finished))
      return done
    }
    mainTurn = false
    askedTools.clear()
    toolDialog = false
    commandDialog = false
    await reportSubagents($)
    await post($, { status: (await agentsActive($)) ? 'busy' : 'idle', dialog: dialogOpen() })
    await reportStatus($)
    await reportCompaction($)
    return done
  })

  on('classic.SessionStart', async ($, e, next) => {
    await forwardHook($, 'session-start', e)
    await reportSessionReset($, e.source, e.context_tokens)
    return next(e)
  })

  on('classic.PostModelSwitch', async ($, e, next) => {
    await reportStatus($, { model: e.to_model, effort: await configuredEffort($) })
    const switched = await next(e)
    await reportCompaction($)
    return switched
  })

  on('classic.PermissionRequest', async ($, e, next) => {
    toolDialog = true
    await post($, { status: 'waiting', dialog: true })
    const result = await next(e)
    if (result.decision) return result
    const promptId = await forwardHook($, 'permission', e)
    const decision = promptId ? await remoteDecision($, promptId) : undefined
    return decision ? { ...result, decision } : result
  })

  on('classic.Elicitation', async ($, e, next) => {
    elicitDialog = true
    await post($, { status: 'waiting', dialog: true })
    return next(e)
  })

  on('classic.ElicitationResult', async ($, e, next) => {
    elicitDialog = false
    await post($, { status: 'busy', dialog: dialogOpen() })
    return next(e)
  })

  on('classic.Notification', async ($, e, next) => {
    if (e.notification_type === 'idle_prompt') await forwardHook($, 'notification', e)
    return next(e)
  })

  on('tool.call', async ($, e, next) => {
    const input = e as unknown as Record<string, unknown>
    if (e.agentId !== undefined) {
      subagentTool.set(e.agentId, String(e.tool))
      pushActivity(e.agentId, toolSummary(input))
      void reportSubagents($)
    }
    const call = trackCall(input)
    if (call) await reportShells($)
    const result = await next(e).catch(async (err: unknown) => {
      if (call && endShell(call, 'killed')) await reportShells($)
      throw err
    })
    await settleTool($, e.tool_use_id)
    const denied = 'deny' in result && result.deny
    // A foreground call the model moved to the background goes on as a shell under the same row.
    const tracked = !denied && trackShell(e as Parameters<typeof trackShell>[0], result, call)
    if (call && !tracked) endShell(call, denied ? 'killed' : 'isError' in result && result.isError ? 'failed' : 'completed')
    // A stopped task gets no task message, and the Stop hook's list does not say how it ended.
    const stopped = e.tool === 'TaskStop' && !denied && !('isError' in result && result.isError) && (input.task_id ?? input.shell_id)
    if (typeof stopped === 'string') endShell(stopped, 'killed')
    if (call || tracked || stopped) await reportShells($)
    return result
  })

  on('classic.UserPromptSubmit', async ($, e, next) => {
    await post($, { permissionMode: e.permission_mode })
    const context = await forwardHook($, 'prompt-submit', e)
    const result = await next(e)
    if (!context) return result
    return { ...result, additionalContext: [...(result.additionalContext ?? []), context] }
  })

  on('prompt.change', async ($, e, next) => {
    const turns = await $.session.turns()
    const rewound = turns < lastTurns
    lastTurns = turns
    if (e.origin.kind !== 'engine' || !rewound || !e.text.trim()) return next(e)
    const delivered = await forwardHook($, 'prompt-restore', { text: e.text })
    if (delivered === 'restored') void $.prompt.fill({ text: '', mode: 'replace' })
    return next(e)
  })

  on('session.end', async ($, e, next) => {
    if (e.reason !== 'clear' && e.reason !== 'resume') await post($, { status: 'exited', subagents: [], shells: [] })
    return next(e)
  })

  on('classic.Stop', async ($, e, next) => {
    await post($, { permissionMode: e.permission_mode, effort: e.effort?.level })
    await dropEndedShells($, e.background_tasks)
    if (!e.stop_hook_active) await forwardHook($, 'stop', e)
    return next(e)
  })

  on('classic.SubagentStop', async ($, e, next) => {
    await dropEndedShells($, e.background_tasks)
    return next(e)
  })
}
