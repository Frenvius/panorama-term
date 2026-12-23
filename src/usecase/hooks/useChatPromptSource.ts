import type { ChatAgentSelection, ChatCatalog, ChatCatalogModel, ChatEffort, ChatPermissionMode, ChatProvider, ChatSession, ChatSlashCommand } from '~/domain/interfaces/chatSession.interface';
import type { PromptBarSource, PromptBarSuggestion } from '~/domain/interfaces/promptBar.interface';
import type { ChatStateFold } from '~/usecase/converter/chatSession.converter';
import type { CwdFileHit } from '~/adapter/fs/fs.client';

import React from 'react';

import { fuzzyMatch } from '~/usecase/util/fuzzy';
import { stripImageMarkers } from '~/usecase/util/imageMarkers';
import { searchCwdFiles } from '~/adapter/fs/fs.client';
import { EFFORTS, PERMISSION_MODES, PROVIDER_LABEL, PROVIDER_ORDER } from '~/components/Canvas/ChatTile/constants';
import { EFFORT_LEVELS } from '~/components/Terminal/AgentBar/constants';
import { NO_MATCH, slashScore } from '~/components/commons/PromptBar/suggestMatch';
import { formatCombo, getBinding } from '~/usecase/util/keybindings';

export const CHAT_HISTORY_KEY = 'chat:prompthistory';

const CYCLED_PERMISSION_MODES: ChatPermissionMode[] = ['ask', 'accept_edits', 'auto'];

const LOCAL_COMMANDS: ChatSlashCommand[] = [
  { name: '/new', description: 'Start a new conversation', argument_hint: null },
  { name: '/clear', description: 'Clear the conversation and start fresh', argument_hint: null }
];

const COMPACT_COMMAND: ChatSlashCommand = { name: '/compact', description: 'Compact the conversation context', argument_hint: null };

const LOCAL_COMMAND_NAMES = new Set(LOCAL_COMMANDS.map((c) => c.name));

const TERMINAL_ONLY_COMMANDS = new Set(
  [
    'add-dir', 'agents', 'autocompact', 'bashes', 'bug', 'color', 'config', 'doctor', 'effort', 'exit', 'export', 'fast',
    'feedback', 'focus', 'heapdump', 'help', 'hooks', 'ide', 'import', 'install-github-app', 'keybindings', 'login',
    'logout', 'mcp', 'memory', 'migrate-installer', 'mobile', 'model', 'output-style', 'permissions', 'plugin',
    'privacy-settings', 'quit', 'release-notes', 'rename', 'resume', 'rewind', 'sandbox', 'status', 'statusline',
    'stickers', 'tasks', 'terminal-setup', 'theme', 'todos', 'upgrade', 'vim'
  ].map((name) => `/${name}`)
);

const COMPACT_HIDDEN = new Set([...TERMINAL_ONLY_COMMANDS, '/compact']);

interface UseChatPromptSourceParams {
  tileId: string;
  catalog: ChatCatalog | null;
  favorites: string[];
  selection: ChatAgentSelection;
  changeSelection: (patch: Partial<ChatAgentSelection>) => void;
  toggleFavorite: (key: string) => void;
  refreshModels: () => Promise<void>;
  session: ChatSession | null;
  chatState: ChatStateFold;
  pendingPermissionId: string | null;
  lastCost: number | null;
  compacting: boolean;
  cwd: string;
  send: (text: string, images: string[]) => boolean;
  compact: () => boolean;
  newChat: () => void;
  interrupt: () => void;
  viewingSubagent: string;
  viewSubagent: (id: string) => void;
}


const contextWindowLabel = (tokens: number): string =>
  tokens >= 1_000_000 ? `${Math.round(tokens / 100_000) / 10}M` : `${Math.round(tokens / 1000)}k`;

const moreRank = (model: ChatCatalogModel): number => (model.section === 'more' ? 1 : 0);

const rankFileHits = (hits: CwdFileHit[], query: string): PromptBarSuggestion[] =>
  hits
    .map((hit) => ({ hit, score: fuzzyMatch(query, hit.path) }))
    .filter((entry): entry is { hit: CwdFileHit; score: number[] } => entry.score !== null)
    .sort((a, b) => a.score[0] - b.score[0] || a.hit.path.length - b.hit.path.length || a.hit.path.localeCompare(b.hit.path))
    .slice(0, 50)
    .map(({ hit }) => ({ id: hit.path, display: hit.path, icon: hit.dir ? 'dir' : 'file' }));

export const useChatPromptSource = ({
  tileId,
  catalog,
  favorites,
  selection,
  changeSelection,
  toggleFavorite,
  refreshModels,
  session,
  chatState,
  pendingPermissionId,
  lastCost,
  compacting,
  cwd,
  send,
  compact,
  newChat,
  interrupt,
  viewingSubagent,
  viewSubagent
}: UseChatPromptSourceParams): PromptBarSource => {
  const provider = catalog?.providers.find((p) => p.provider === selection.provider);
  const supportsPlan = provider?.permissionModes.includes('plan') === true;
  const cycleModes: ChatPermissionMode[] = supportsPlan ? [...CYCLED_PERMISSION_MODES, 'plan'] : CYCLED_PERMISSION_MODES;
  const modelId = selection.model ?? provider?.defaultModel ?? null;
  const knownModel = provider?.models.some((m) => m.id === selection.model) ?? true;

  React.useEffect(() => {
    if (!provider?.defaultModel) return;
    if (selection.model !== null && knownModel) return;
    changeSelection({ model: provider.defaultModel });
  }, [provider?.defaultModel, selection.model, knownModel]);
  const model = provider?.models.find((m) => m.id === modelId);
  const accounts = provider?.accounts ?? [];
  const currentAccount = accounts.some((a) => a.id === selection.account)
    ? selection.account ?? null
    : accounts.find((a) => a.isDefault)?.id ?? null;
  const running = session?.status === 'running';
  const providerCommands = chatState.commands.length ? chatState.commands : session?.commands ?? [];
  const mcpServerCount = (chatState.mcpServers ?? session?.mcp_servers ?? []).length;
  const commandList = React.useMemo(() => {
    const locals = provider?.compact ? [...LOCAL_COMMANDS, COMPACT_COMMAND] : LOCAL_COMMANDS;
    const names = new Set(locals.map((c) => c.name));
    const blocked = provider?.compact ? TERMINAL_ONLY_COMMANDS : COMPACT_HIDDEN;
    return {
      all: [...locals, ...providerCommands.filter((c) => !names.has(c.name) && !blocked.has(c.name))],
      names
    };
  }, [providerCommands, provider?.compact]);

  const submit = async (text: string, images: string[]) => {
    const command = stripImageMarkers(text);
    if (LOCAL_COMMAND_NAMES.has(command)) {
      newChat();
      return;
    }
    if (command === '/compact') {
      if (!compact()) throw new Error('chat session not connected');
      return;
    }
    if (!send(text.trim(), images)) throw new Error('chat session not connected');
  };

  const escape = () => {
    if (!running) return false;
    interrupt();
    return true;
  };

  const fetchSlash = React.useCallback(
    (query: string): PromptBarSuggestion[] => {
      const q = query.toLowerCase();
      return commandList.all
        .map((c) => ({ c, score: slashScore({ name: c.name, desc: c.description ?? '' }, q) }))
        .filter(({ score }) => score < NO_MATCH)
        .sort((a, b) => a.score - b.score)
        .map(({ c }) => ({
          id: c.name,
          display: c.name,
          subtext: [c.description, c.argument_hint].filter(Boolean).join(' · ') || undefined,
          icon: 'cmd',
          takesArg: !commandList.names.has(c.name)
        }));
    },
    [commandList]
  );

  const fetchFiles = React.useCallback(
    (query: string): Promise<PromptBarSuggestion[]> => {
      const q = query.trim();
      if (!q) return Promise.resolve([]);
      return searchCwdFiles(cwd, q, 100)
        .then((hits) => rankFileHits(hits, q))
        .catch(() => [] as PromptBarSuggestion[]);
    },
    [cwd]
  );

  const permissionOptions = PERMISSION_MODES.map((m) => ({ value: m.value, label: m.label }));
  if (supportsPlan) permissionOptions.push({ value: 'plan', label: 'Plan' });

  const allowedEfforts = model?.efforts?.length ? model.efforts : null;
  const effort = selection.effort ?? model?.defaultEffort ?? '';
  const effortOptions = (allowedEfforts ? EFFORTS.filter((e) => allowedEfforts.includes(e.value)) : EFFORTS).map((e) => ({
    id: e.value,
    label: e.label,
    color: EFFORT_LEVELS.find((l) => l.id === e.value)?.color
  }));

  const providers = catalog?.providers.length
    ? catalog.providers
    : PROVIDER_ORDER.map((p) => ({ provider: p, label: PROVIDER_LABEL[p], models: [] }));

  const context = chatState.context;
  const windowTokens = context?.window_tokens ?? model?.contextWindow ?? null;
  const progress = context && windowTokens ? Math.min(100, Math.round((context.used_tokens / windowTokens) * 100)) : undefined;
  const windowLabel = windowTokens ? contextWindowLabel(windowTokens) : undefined;
  const modelName = model?.label ?? modelId ?? 'Model';
  const lastUsage = chatState.lastUsage;
  const contextDetail = context
    ? {
        compacting,
        turns: chatState.turnCount,
        windowTokens,
        usedTokens: context.used_tokens,
        compactions: chatState.compactions,
        lastTurn: lastUsage
          ? {
              input: lastUsage.input_tokens,
              output: lastUsage.output_tokens,
              cacheRead: lastUsage.cache_read_tokens,
              cacheWrite: lastUsage.cache_write_tokens
            }
          : null
      }
    : undefined;

  const compactNow = () => {
    compact();
  };

  const pickModel = (providerId: string, modelId: string | null) => {
    changeSelection({ provider: providerId as ChatProvider, model: modelId });
    const fastCapable =
      catalog?.providers.find((p) => p.provider === providerId)?.models.find((m) => m.id === modelId)?.fast === true;
    if (!fastCapable) changeSelection({ fast: false });
  };

  const steerCombo = formatCombo(getBinding('chat.steer'));
  const hint =
    pendingPermissionId !== null
      ? '[y] allow · [a] session · [n] deny'
      : running
        ? `Enter queue · Shift+Enter newline · ${steerCombo} steer${provider?.steer === 'interrupt' ? ' (interrupts and resends)' : ''} · Esc interrupt`
        : 'Enter send · Shift+Enter newline';

  return {
    identity: { tileId, kind: selection.provider },
    state: {
      placeholder: `Tell ${selection.provider === 'custom' ? modelName : PROVIDER_LABEL[selection.provider]} what to do... (/ commands, up-arrow history)`,
      hint,
      ghost: chatState.suggestion ?? undefined,
      draftKey: `chat:draft:${tileId}`,
      historyKey: CHAT_HISTORY_KEY,
      suggest: commandList.all.length ? { slash: fetchSlash, file: fetchFiles } : undefined,
      mentionCwd: session?.cwd ?? cwd,
      effortOptions,
      currentEffort: effort,
      modelButtonLabel: windowLabel ? `${modelName} · ${windowLabel}` : modelName,
      statusModel: windowLabel ? { label: modelName, context: windowLabel } : { label: modelName },
      modelPicker: {
        providers: providers.map((p) => ({
          provider: p.provider,
          label: p.label,
          models: [...p.models].sort((a, b) => moreRank(a) - moreRank(b)).map((m) => ({ id: m.id, label: m.label })),
          defaultModel: 'defaultModel' in p ? p.defaultModel : null
        })),
        favorites,
        selectedProvider: selection.provider,
        selectedModel: modelId,
        fast: selection.fast ?? false,
        fastAvailable: Boolean(model?.fast),
        onToggleFast: () => changeSelection({ fast: !(selection.fast ?? false) }),
        pickModel,
        toggleFavorite,
        refreshModels
      },
      permissionOptions,
      currentPermission: selection.permissionMode,
      subagents: chatState.subagents
        .filter((s) => s.status === 'running')
        .map((s) => ({ id: s.id, status: s.status, description: s.description })),
      viewingSubagent,
      shells: chatState.shells
        .filter((h) => h.status === 'running')
        .map((h) => ({ id: h.id, command: h.command, outputFile: h.output_file })),
      progress,
      contextTokens: context?.used_tokens,
      costUsd: lastCost,
      contextDetail,
      accounts: accounts.map((a) => ({ id: a.id, label: a.label, isDefault: a.isDefault })),
      currentAccount,
      extrasVisible: mcpServerCount > 0
    },
    actions: {
      submit,
      escape,
      compact: provider?.compact ? compactNow : undefined,
      setEffort: (id: string) => changeSelection({ effort: id as ChatEffort }),
      setPermissionMode: (mode: string) => changeSelection({ permissionMode: mode as ChatPermissionMode }),
      cyclePermission: () => changeSelection({ permissionMode: cycleModes[(cycleModes.indexOf(selection.permissionMode) + 1) % cycleModes.length] }),
      setAccount: (id: string) => changeSelection({ account: id }),
      viewSubagent
    }
  };
};