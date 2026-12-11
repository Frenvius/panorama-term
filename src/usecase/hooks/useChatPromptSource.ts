import type { ChatAgentSelection, ChatCatalog, ChatEffort, ChatPermissionMode, ChatProvider, ChatSession } from '~/domain/interfaces/chatSession.interface';
import type { PromptBarSource, PromptBarSuggestion } from '~/domain/interfaces/promptBar.interface';
import type { ChatStateFold } from '~/usecase/converter/chatSession.converter';

import React from 'react';

import { EFFORTS, PERMISSION_MODES, PROVIDER_LABEL, PROVIDER_ORDER } from '~/components/Canvas/ChatTile/constants';
import { EFFORT_LEVELS } from '~/components/Terminal/AgentBar/constants';
import { NO_MATCH, slashScore } from '~/components/commons/PromptBar/suggestMatch';

export const CHAT_HISTORY_KEY = 'chat:prompthistory';

const IMAGE_MARKER_RE = /\[Image #\d+\]/g;

interface UseChatPromptSourceParams {
  tileId: string;
  catalog: ChatCatalog | null;
  favorites: string[];
  selection: ChatAgentSelection;
  changeSelection: (patch: Partial<ChatAgentSelection>) => void;
  toggleFavorite: (key: string) => void;
  session: ChatSession | null;
  chatState: ChatStateFold;
  queued: number;
  pendingPermissionId: string | null;
  lastCost: number | null;
  send: (text: string, images: string[]) => void;
  interrupt: () => void;
}

const modelEffortsFor = (catalog: ChatCatalog | null, selection: ChatAgentSelection): ChatEffort[] | null => {
  const provider = catalog?.providers.find((p) => p.provider === selection.provider);
  const model = provider?.models.find((m) => m.id === selection.model);
  return model?.efforts ?? null;
};

export const useChatPromptSource = ({
  tileId,
  catalog,
  favorites,
  selection,
  changeSelection,
  toggleFavorite,
  session,
  chatState,
  queued,
  pendingPermissionId,
  lastCost,
  send,
  interrupt
}: UseChatPromptSourceParams): PromptBarSource => {
  const provider = catalog?.providers.find((p) => p.provider === selection.provider);
  const model = provider?.models.find((m) => m.id === selection.model);
  const accounts = provider?.accounts ?? [];
  const running = session?.status === 'running';
  const commands = chatState.commands;

  const submit = (text: string, images: string[]) => {
    send(text.replace(IMAGE_MARKER_RE, '').trim(), images);
  };

  const escape = () => {
    if (!running) return false;
    interrupt();
    return true;
  };

  const fetchSlash = React.useCallback(
    (query: string): PromptBarSuggestion[] => {
      const q = query.toLowerCase();
      return commands
        .map((c) => ({ c, score: slashScore({ name: c.name, desc: c.description ?? '' }, q) }))
        .filter(({ score }) => score < NO_MATCH)
        .sort((a, b) => a.score - b.score)
        .map(({ c }) => ({
          id: c.name,
          display: c.name,
          subtext: [c.description, c.argument_hint].filter(Boolean).join(' · ') || undefined,
          icon: 'cmd',
          takesArg: true
        }));
    },
    [commands]
  );

  const allowedEfforts = modelEffortsFor(catalog, selection);
  const effortOptions = (allowedEfforts ? EFFORTS.filter((e) => allowedEfforts.includes(e.value)) : EFFORTS).map((e) => ({
    id: e.value,
    label: e.label,
    tone: e.tone,
    color: EFFORT_LEVELS.find((l) => l.id === e.value)?.color
  }));

  const providers = catalog?.providers.length
    ? catalog.providers
    : PROVIDER_ORDER.map((p) => ({ provider: p, label: PROVIDER_LABEL[p], models: [] }));

  const context = chatState.context;
  const progress = context?.window_tokens ? Math.min(100, Math.round((context.used_tokens / context.window_tokens) * 100)) : undefined;

  const pickModel = (providerId: string, modelId: string | null) => {
    changeSelection({ provider: providerId as ChatProvider, model: modelId });
    const fastCapable =
      catalog?.providers.find((p) => p.provider === providerId)?.models.find((m) => m.id === modelId)?.fast === true;
    if (!fastCapable) changeSelection({ fast: false });
  };

  const hint =
    pendingPermissionId !== null
      ? '[y] allow · [a] session · [n] deny'
      : running
        ? 'Enter send · Shift+Enter newline · Esc interrupt'
        : 'Enter send · Shift+Enter newline';

  return {
    identity: { tileId, kind: selection.provider },
    state: {
      placeholder: `Tell ${PROVIDER_LABEL[selection.provider]} what to do... (up-arrow history)`,
      hint,
      queued,
      draftKey: `chat:draft:${tileId}`,
      historyKey: CHAT_HISTORY_KEY,
      suggest: commands.length ? { slash: fetchSlash } : undefined,
      effortOptions,
      currentEffort: selection.effort ?? '',
      modelButtonLabel: selection.model === null ? 'Default' : model?.label ?? selection.model,
      modelPicker: {
        providers: providers.map((p) => ({
          provider: p.provider,
          label: p.label,
          models: p.models.map((m) => ({ id: m.id, label: m.label }))
        })),
        favorites,
        selectedProvider: selection.provider,
        selectedModel: selection.model ?? null,
        selectedEffort: selection.effort ?? null,
        efforts: effortOptions,
        fast: selection.fast ?? false,
        fastAvailable: Boolean(model?.fast),
        onToggleFast: () => changeSelection({ fast: !(selection.fast ?? false) }),
        pickModel,
        pickEffort: (effortId: string) => changeSelection({ effort: effortId as ChatEffort }),
        toggleFavorite
      },
      permissionOptions: PERMISSION_MODES.map((m) => ({ value: m.value, label: m.label })),
      currentPermission: selection.permissionMode,
      subagents: chatState.subagents.map((s) => ({ id: s.id, status: s.status, description: s.description })),
      shells: chatState.shells.map((h) => ({ id: h.id, command: h.command })),
      progress,
      costUsd: lastCost,
      accounts: accounts.map((a) => ({ id: a.id, label: a.label, isDefault: a.isDefault })),
      currentAccount: selection.account ?? null
    },
    actions: {
      submit,
      escape,
      setEffort: (id: string) => changeSelection({ effort: id as ChatEffort }),
      setPermissionMode: (mode: string) => changeSelection({ permissionMode: mode as ChatPermissionMode }),
      setAccount: (id: string) => changeSelection({ account: id })
    }
  };
};