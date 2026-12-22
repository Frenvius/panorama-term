export interface PtyReadyMessage {
  t: 'ready';
  reused: boolean;
  cols: number;
  rows: number;
  resumeId: string | null;
  resumeAgent: string | null;
  lastActivity?: number;
}

export interface TerminalRestart {
  key: number;
  command?: string;
}

export interface PtyExitMessage {
  t: 'exit';
}

export interface PtyErrorMessage {
  t: 'error';
  msg: string;
}

export interface PtyCwdMessage {
  t: 'cwd';
  cwd: string;
  branch?: string | null;
}

export interface AgentModel {
  id: string;
  provider: string;
  efforts: string[];
  contextWindow?: number;
}

export interface AgentCommand {
  name: string;
  desc: string;
  source?: string;
}

export interface CatalogModel {
  id: string;
  name: string;
  fast?: boolean;
  notice?: string;
  efforts?: string[];
  section: 'main' | 'more';
  defaultEffort?: string;
  contextWindow?: number;
}

export interface Subagent {
  id: string;
  type?: string;
  tool?: string;
  status: string;
  startedAt?: number;
  description: string;
  // What it reports doing now, when that differs from the description; a model's text.
  label?: string;
  model?: string;
  tokens?: number;
  // Its last tool calls, one line each, newest last.
  activity?: string[];
}

export type Ended<T> = T & { status: string };

export interface BackgroundShell {
  id: string;
  command: string;
  startedAt?: number;
  outputFile?: string;
  description?: string;
  // A Monitor task rather than a shell.
  monitor?: boolean;
}

export interface ClaudeState {
  agent?: string;
  models?: AgentModel[];
  modelOptions?: string[];
  modelCatalog?: CatalogModel[];
  commands?: AgentCommand[];
  commandArgs?: Record<string, string[]>;
  efforts?: string[];
  model?: string;
  mode?: string;
  permissionMode?: string;
  contextTokens?: number;
  effort?: string;
  defaultModel?: string;
  status?: string;
  compactAt?: number;
  contextPercent?: number;
  contextWindow?: number;
  compactWindow?: number;
  costUsd?: number;
  sessionName?: string;
  outputStyle?: string;
  thinking?: boolean;
  rateFiveHour?: number;
  rateSevenDay?: number;
  suggestion?: string;
  dialog?: boolean;
  linesAdded?: number;
  linesRemoved?: number;
  reset?: boolean;
  lastStatus?: string;
  sessionReset?: string;
  viewing?: string;
  subagents?: Subagent[];
  shells?: BackgroundShell[];
  // Tasks that ended, newest last, with how: completed, failed or killed.
  endedShells?: Ended<BackgroundShell>[];
  endedAgents?: Ended<Subagent>[];
}

export interface PtyClaudeMessage extends ClaudeState {
  t: 'claude';
}

export interface PtyClipboardMessage {
  t: 'clipboard';
  text: string;
}

export interface PtyTitleMessage {
  t: 'title';
  title: string;
}

export interface PtyNotifyMessage {
  t: 'notify';
  title: string;
  body: string;
}

export interface AgentEvent {
  agent?: string;
  event: string;
  sessionId?: string;
  project?: string;
  query?: string;
  response?: string;
  toolName?: string;
  message?: string;
}

export interface PtyAgentEventMessage extends AgentEvent {
  t: 'agentEvent';
}

export interface PtyPromptRestoreMessage {
  t: 'promptRestore';
  text: string;
}

export interface PtyProgressMessage {
  t: 'progress';
  state: number;
  pct: number;
}

export type PtyServerMessage =
  | PtyReadyMessage
  | PtyExitMessage
  | PtyErrorMessage
  | PtyCwdMessage
  | PtyClaudeMessage
  | PtyClipboardMessage
  | PtyTitleMessage
  | PtyNotifyMessage
  | PtyAgentEventMessage
  | PtyProgressMessage
  | PtyPromptRestoreMessage;

export interface GridFrame {
  rows: number;
  cols: number;
  cursorRow: number;
  cursorCol: number;
  cursorHidden: boolean;
  mouseMode: number;
  offset: number;
  topLine: number;
  alt: boolean;
  lines: string[];
  attrs: Uint32Array;
}

export interface SearchMatch {
  line: number;
  col: number;
  len: number;
}

export interface PtySearchResult {
  matches: SearchMatch[];
  truncated: boolean;
}
