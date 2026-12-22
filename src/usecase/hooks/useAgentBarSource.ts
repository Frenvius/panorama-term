import type { AgentBarProps, ParsedStatus } from '~/components/Terminal/AgentBar/types';
import type { PromptBarSource, PromptBarSuggestion } from '~/domain/interfaces/promptBar.interface';
import type { ClaudeState } from '~/domain/interfaces/pty.interface';
import type { AgentType } from '~/components/Terminal/AgentBar/parse';
import type { PromptEditorController } from './usePromptEditor';

import React from 'react';

import { subscribePromptRestore } from '~/usecase/util/promptRestore';
import { useOrchCoordinator } from '~/usecase/hooks/useOrchCoordinator';
import { submitPtyMessage } from '~/adapter/pty/sidecar.client';
import { getTasksAuto, reportAgents, reportShells, requestTasksTile, tasksInTile } from '~/usecase/util/bgTasks';
import { visibleModels, rememberProviders, getHiddenProviders, AGENT_PROVIDERS_EVENT } from '~/usecase/util/agentProviders';
import { NO_MATCH, slashScore } from '~/components/commons/PromptBar/suggestMatch';
import { findModel, effortDesc, contextLabel, modelEfforts, hasOptional1M } from '~/components/Terminal/AgentBar/model';
import {
  trackMode,
  inputTopRow,
  readFooter,
  hasAgentUi,
  aliasLabel,
  prettyMode,
  prettyModel,
  declaredAgent,
  countFrameInputChars,
  countInputImages,
  parseStatusLines,
  parseCodexFooter,
  detectAgentIdentity,
  type ModeTrack
} from '~/components/Terminal/AgentBar/parse';
import {
  BPM_END,
  draftKey,
  BPM_START,
  HISTORY_KEY,
  EFFORT_LEVELS,
  CLAUDE_MODELS,
  KIMI_SLASH_COMMANDS,
  CLAUDE_SLASH_COMMANDS,
  CODEX_SLASH_COMMANDS,
  FALLBACK_MODEL_CATALOG,
  ANTIGRAVITY_SLASH_COMMANDS
} from '~/components/Terminal/AgentBar/constants';
import { consolidateParts, draftToSendParts } from '~/components/commons/PromptBar/editor';

import type { AgentSlashCommand } from '~/components/Terminal/AgentBar/constants';
import type { AgentCommand, CatalogModel } from '~/domain/interfaces/pty.interface';

interface UseAgentBarSourceParams extends AgentBarProps {
  controllerRef: React.RefObject<PromptEditorController | null>;
}

const claudeCommands = (live?: AgentCommand[]): AgentSlashCommand[] =>
  live?.length
    ? live
        .filter((c, i) => live.findIndex((other) => other.name === c.name) === i)
        .map((c) => ({ ...CLAUDE_SLASH_COMMANDS.find((k) => k.name === c.name), name: c.name, desc: c.desc }))
    : CLAUDE_SLASH_COMMANDS;

const claudeModels = (options?: string[]) =>
  options?.length
    ? options.map((name) => ({ name, desc: CLAUDE_MODELS.find((m) => m.name === name)?.desc ?? '' }))
    : CLAUDE_MODELS;

const sameStatus = (a: ParsedStatus, b: ParsedStatus): boolean =>
  a.mode === b.mode && a.model === b.model && a.effort === b.effort && a.focused === b.focused && a.progress === b.progress && a.contextInfo === b.contextInfo;

const pause = (ms: number): Promise<void> => new Promise((r) => setTimeout(r, ms));

const windowLabel = (tokens: number): string => (tokens >= 1_000_000 ? '1M' : `${Math.round(tokens / 1000)}k`);

const matchCatalogId = (catalog: CatalogModel[], raw: string | undefined): string =>
  raw ? (findModel(catalog, raw.toLowerCase())?.id ?? '') : '';

const modelLabel = (entry: CatalogModel | undefined, is1M: boolean): string => {
  if (!entry) return 'Model';
  const context = contextLabel(entry, is1M);
  return context ? `${entry.name} · ${context}` : entry.name;
};

const PLACEHOLDER: Record<AgentType | 'default', string> = {
  antigravity: 'Tell Antigravity what to do... (up-arrow history)',
  codex: 'Tell Codex what to do... (/ commands, up-arrow history)',
  opencode: 'Tell OpenCode what to do... (up-arrow history)',
  pi: 'Tell pi what to do... (up-arrow history)',
  kimi: 'Tell Kimi what to do... (/ commands, up-arrow history)',
  generic: 'Tell Agent what to do... (up-arrow history)',
  claude: 'Tell Claude what to do... (/ commands, up-arrow history)',
  default: 'Tell Claude what to do... (/ commands, up-arrow history)'
};

export const useAgentBarSource = ({ tileId, sessionId, active, send, getLines, getFrame, getStructured, focusTerminal, onAgentActive, onShiftPx, controllerRef }: UseAgentBarSourceParams) => {
  const [agentType, setAgentType] = React.useState<AgentType | null>(null);
  const [hiddenProviders, setHiddenProviders] = React.useState(getHiddenProviders);
  const [status, setStatus] = React.useState<ParsedStatus>({});
  const [scraped, setScraped] = React.useState<{ model: string; contextInfo?: string } | null>(null);
  const [structured, setStructured] = React.useState<ClaudeState | null>(null);
  const [liveMode, setLiveMode] = React.useState<string | undefined>(undefined);
  const [questionMode, setQuestionMode] = React.useState(false);
  const [manualHide, setManualHide] = React.useState(false);
  const [pending, setPending] = React.useState(0);
  const [gridRows, setGridRows] = React.useState(0);
  const [inputTop, setInputTop] = React.useState<number | null>(null);

  const sendChainRef = React.useRef<Promise<void>>(Promise.resolve());
  const pendingRewoundRef = React.useRef<string | null>(null);
  const barOpenRef = React.useRef<boolean | null>(null);
  const activeRef = React.useRef(active);
  const agentTypeRef = React.useRef<AgentType | null>(null);
  const seenRef = React.useRef(false);
  const lastSeenRef = React.useRef(0);
  const lastLinesRef = React.useRef<string[] | null>(null);
  const lastPresentRef = React.useRef(false);
  activeRef.current = active;
  agentTypeRef.current = agentType;

  const hidden = questionMode || manualHide;
  const visible = agentType !== null && agentType !== 'opencode';
  const liveSuggestion = agentType === 'claude' ? structured?.suggestion ?? '' : '';

  React.useEffect(() => {
    const SCAN_MS = 350;
    const GONE_MS = 2500;
    let qMode = false;
    let qTarget: boolean | null = null;
    let qTimer: ReturnType<typeof setTimeout> | undefined;
    let modes: ModeTrack = {};

    const syncMode = (scrape: string | null, live: ClaudeState | null) => {
      modes = trackMode(modes, scrape, live?.permissionMode ?? live?.mode);
      setLiveMode(modes.value);
    };

    const syncQuestion = (qm: boolean) => {
      if (qm === qMode) {
        if (qTimer) {
          clearTimeout(qTimer);
          qTimer = undefined;
          qTarget = null;
        }
        return;
      }
      if (qTarget === qm) return;
      if (qTimer) clearTimeout(qTimer);
      qTarget = qm;
      qTimer = setTimeout(() => {
        qMode = qm;
        qTimer = undefined;
        qTarget = null;
        setQuestionMode(qm);
      }, 150);
    };

    const scan = () => {
      const lines = getLines();
      const bufferText = lines.slice(-25).join('\n');
      const now = Date.now();
      const currentType = agentTypeRef.current;
      if (lines === lastLinesRef.current && currentType !== 'codex' && declaredAgent(getStructured()) !== 'codex') {
        if (seenRef.current) {
          if (!lastPresentRef.current && now - lastSeenRef.current > GONE_MS) {
            seenRef.current = false;
            setAgentType(null);
          } else {
            const live = getStructured();
            const declared = declaredAgent(live);
            if (declared && currentType === 'generic') setAgentType(declared);
            setStructured(live);
            syncMode(null, live);
            if (typeof live?.dialog === 'boolean') syncQuestion(live.dialog);
          }
        }
        return;
      }
      lastLinesRef.current = lines;
      const liveState = getStructured();
      const present = liveState?.agent === 'codex' && liveState.status === 'exited'
        ? false
        : hasAgentUi(bufferText) || (declaredAgent(liveState) === 'codex');
      lastPresentRef.current = present;

      if (present) {
        lastSeenRef.current = now;
        seenRef.current = true;
        if (!currentType || currentType === 'generic') {
          const identity = declaredAgent(getStructured()) ?? detectAgentIdentity(lines.join('\n'));
          if (identity || !currentType) setAgentType(identity ?? 'generic');
        }
      } else if (seenRef.current && now - lastSeenRef.current > GONE_MS) {
        seenRef.current = false;
        setAgentType(null);
      }
      if (!seenRef.current) return;

      setGridRows(lines.length);
      const isCodex = currentType === 'codex' || liveState?.agent === 'codex' || detectAgentIdentity(bufferText) === 'codex';
      setInputTop(inputTopRow(getFrame(), isCodex ? 'codex' : currentType));
      const footer = readFooter(lines);
      const nextStatus = isCodex
        ? parseCodexFooter(lines)
        : parseStatusLines(footer.status);
      setStatus((prev) => (sameStatus(prev, nextStatus) ? prev : nextStatus));
      const live = getStructured();
      const model = live?.viewing ? undefined : footer.model;
      if (model) {
        setScraped((prev) => (prev && prev.model === model.model && prev.contextInfo === model.contextInfo ? prev : model));
      }
      setStructured(live);
      syncMode(footer.boxed && footer.status.length ? nextStatus.mode ?? 'default' : null, live);
      syncQuestion(typeof live?.dialog === 'boolean' ? live.dialog : footer.questionMode);
    };

    scan();
    const id = window.setInterval(scan, SCAN_MS);
    return () => {
      clearInterval(id);
      if (qTimer) clearTimeout(qTimer);
    };
  }, [getLines, getFrame, getStructured]);

  const catalog = structured?.models;
  const commandArgs = agentType === 'claude' ? structured?.commandArgs : undefined;

  React.useEffect(() => {
    const sync = () => setHiddenProviders(getHiddenProviders());
    window.addEventListener(AGENT_PROVIDERS_EVENT, sync);
    return () => window.removeEventListener(AGENT_PROVIDERS_EVENT, sync);
  }, []);

  React.useEffect(() => {
    if (catalog) rememberProviders(catalog.map((entry) => entry.provider));
  }, [catalog]);

  const onAgentActiveRef = React.useRef(onAgentActive);
  onAgentActiveRef.current = onAgentActive;

  React.useEffect(() => {
    onAgentActiveRef.current?.(agentType);
  }, [agentType]);

  React.useEffect(() => {
    if (agentType) return;
    setStatus({});
    setScraped(null);
    setStructured(null);
    setQuestionMode(false);
    setManualHide(false);
  }, [agentType]);

  const piModels = React.useMemo(
    () => visibleModels(catalog ?? [], hiddenProviders),
    [catalog, hiddenProviders]
  );

  const receiveRewoundPromptRef = React.useRef<(text: string) => void>(() => undefined);
  receiveRewoundPromptRef.current = (text: string) => {
    if (!visible || !controllerRef.current || manualHide) {
      send(`${BPM_START}${text}${BPM_END}`);
      return;
    }
    if (questionMode) {
      pendingRewoundRef.current = text;
      return;
    }
    controllerRef.current.setPromptText(text);
  };

  React.useEffect(
    () => subscribePromptRestore(tileId, (text) => receiveRewoundPromptRef.current(text)),
    [tileId]
  );

  React.useEffect(() => {
    if (questionMode) return;
    const text = pendingRewoundRef.current;
    if (text === null) return;
    pendingRewoundRef.current = null;
    controllerRef.current?.setPromptText(text);
  }, [questionMode]);

  React.useEffect(() => {
    if (!active) {
      barOpenRef.current = null;
      return;
    }
    const barOpen = agentType && !hidden;
    if (barOpenRef.current === barOpen) return;
    barOpenRef.current = barOpen;
    if (barOpen && visible && controllerRef.current) {
      controllerRef.current.focus(true);
      return;
    }
    focusTerminal();
  }, [active, agentType, hidden, focusTerminal]);

  const waitUntil = async (ready: () => boolean, timeout: number) => {
    for (let waited = 0; waited < timeout; waited += 20) {
      if (ready()) return true;
      await pause(20);
    }
    return ready();
  };

  const sendWhenReady = (data: string) => waitUntil(() => send(data), 5000);

  const inputChars = () => countFrameInputChars(getFrame());

  const inputEmpty = () => inputChars() <= 0;

  const clearInput = async () => {
    let emptyFrames = 0;
    for (let round = 0; round < 32; round++) {
      const chars = inputChars();
      if (chars <= 0) {
        emptyFrames++;
        if (emptyFrames >= 2) return true;
        await pause(20);
        continue;
      }
      emptyFrames = 0;
      const amount = Math.min(512, Math.max(64, chars + 32));
      if (!(await sendWhenReady('\x1b[3~'.repeat(amount) + '\x7f'.repeat(amount)))) return false;
      // whatever survives a full delete round is not typed text (ghost suggestion, misread row)
      if (!(await waitUntil(() => inputChars() < chars, 500))) return true;
    }
    return false;
  };

  const sendDraft = async (submission: { text: string; images: string[] }) => {
    const parts = consolidateParts(draftToSendParts(submission));
    if (parts.length === 0) return;
    if (!(await clearInput())) throw new Error('Could not clear Claude input');
    const onlyPart = parts.length === 1 ? parts[0] : undefined;
    if (onlyPart?.type === 'text') {
      if (!(await submitPtyMessage(sessionId, onlyPart.content))) throw new Error('Could not submit Claude input');
      await pause(250);
      await waitUntil(inputEmpty, 1200);
      return;
    }
    let images = countInputImages(getLines());
    for (const part of parts) {
      if (part.type === 'text') {
        if (part.content.length > 0 && !(await sendWhenReady(BPM_START + part.content + BPM_END))) {
          throw new Error('Claude terminal is disconnected');
        }
      } else {
        if (!(await sendWhenReady(`${BPM_START}${part.path}${BPM_END}`))) {
          throw new Error('Claude terminal is disconnected');
        }
        images++;
        await waitUntil(() => countInputImages(getLines()) >= images, 2500);
      }
    }
    if (!(await sendWhenReady('\r'))) throw new Error('Claude terminal is disconnected');
    if (!(await waitUntil(inputEmpty, 400))) {
      send('\r');
    }
    await waitUntil(inputEmpty, 1200);
  };

  const viewSubagent = (agentId: string) => {
    const current = structured?.viewing ?? '';
    const target = current === agentId ? '' : agentId;
    if (target === current) return;
    sendChainRef.current = sendChainRef.current
      .then(() => sendDraft({ text: `/panorama-view ${target}`.trim(), images: [] }))
      .catch((err) => console.error('[agentbar] subagent view failed', err));
  };

  const applyKimiModel = (id: string) => {
    sendChainRef.current = sendChainRef.current
      .then(() => sendDraft({ text: `/model ${id}`, images: [] }))
      .then(async () => {
        if (await waitUntil(() => getLines().some((row) => /select a model/i.test(row)), 4000)) send('\r');
      })
      .catch(() => undefined);
  };

  const fetchSlash = React.useCallback((query: string): PromptBarSuggestion[] => {
    const q = query.toLowerCase();
    const source = agentType === 'claude'
      ? claudeCommands(structured?.commands)
      : agentType === 'codex'
        ? CODEX_SLASH_COMMANDS
      : agentType === 'antigravity'
        ? ANTIGRAVITY_SLASH_COMMANDS
        : agentType === 'kimi'
          ? KIMI_SLASH_COMMANDS
          : [];

    return source
      .map((c) => ({ c, score: slashScore(c, q) }))
      .filter(({ score }) => score < NO_MATCH)
      .sort((a, b) => a.score - b.score)
      .map(({ c }) => ({
        id: c.name,
        display: c.name,
        subtext: c.aliases?.length ? `${c.desc} (${c.aliases.join(', ')})` : c.desc,
        icon: 'cmd',
        takesArg: c.takesArg
      }));
  }, [agentType, structured?.commands]);

  const currentModel = React.useMemo(
    () => piModels.find((entry) => entry.id === structured?.model),
    [piModels, structured]
  );

  const catalogEfforts = React.useMemo(
    () => currentModel?.efforts ?? structured?.efforts ?? [],
    [currentModel, structured]
  );

  const fetchModels = React.useCallback((query: string): PromptBarSuggestion[] => {
    if (agentType === 'codex') return [];
    const q = query.toLowerCase();
    if (agentType === 'kimi') {
      return piModels
        .filter((m) => m.id.toLowerCase().includes(q) || m.provider.toLowerCase().includes(q))
        .map((m) => ({ id: m.id, display: aliasLabel(m.id, m.provider), subtext: m.provider, icon: 'model' }));
    }
    return claudeModels(structured?.modelOptions).filter(
      (m) => m.name.toLowerCase().includes(q) || m.desc.toLowerCase().includes(q)
    ).map((m) => ({ id: m.name, display: m.name, subtext: m.desc, icon: 'model' }));
  }, [agentType, piModels, structured?.modelOptions]);

  const modelCatalog = structured?.modelCatalog?.length ? structured.modelCatalog : FALLBACK_MODEL_CATALOG;

  const is1M = React.useMemo(() => {
    if (structured?.contextWindow) return structured.contextWindow >= 1_000_000;
    if (scraped && /1m/i.test(scraped.contextInfo ?? '')) return true;
    return Boolean(structured && /\[1m\]/i.test(`${structured.model ?? ''} ${structured.defaultModel ?? ''}`));
  }, [scraped, structured]);

  const currentModelId = React.useMemo(() => {
    let base = matchCatalogId(modelCatalog, structured?.model);
    if (scraped && agentType === 'claude') {
      const sm = scraped.model.toLowerCase().match(/(sonnet|fable|opus|haiku)\s*(\d+)(?:[.\s-](\d+))?/);
      base = !sm ? '' : sm[3] ? `claude-${sm[1]}-${sm[2]}-${sm[3]}` : `claude-${sm[1]}-${sm[2]}`;
    }
    return base && is1M && hasOptional1M(base) ? `${base}[1m]` : base;
  }, [scraped, structured, is1M, modelCatalog]);

  const currentEntry = findModel(modelCatalog, currentModelId);
  const efforts = modelEfforts(currentEntry);

  const fetchEfforts = React.useCallback((query: string): PromptBarSuggestion[] => {
    if (agentType === 'codex') return [];
    const q = query.toLowerCase();
    if (agentType === 'kimi') {
      return catalogEfforts
        .filter((level) => level.includes(q))
        .map((level) => {
          const known = EFFORT_LEVELS.find((l) => l.id === level);
          return known
            ? { id: level, color: known.color, display: level, subtext: known.desc, icon: 'effort' as const }
            : { id: level, display: level, icon: 'effort' as const };
        });
    }
    return efforts
      .map((l) => ({ ...l, desc: effortDesc(l, currentEntry) }))
      .filter((l) => l.id.includes(q) || l.desc.toLowerCase().includes(q))
      .map((l) => ({ id: l.id, color: l.color, display: l.id, subtext: l.desc, icon: 'effort' as const }));
  }, [agentType, catalogEfforts, efforts, currentEntry]);

  const fetchArgs = React.useCallback((query: string, command: string): PromptBarSuggestion[] => {
    const q = query.toLowerCase();
    return (commandArgs?.[command] ?? [])
      .filter((option) => option.toLowerCase().includes(q))
      .map((option) => ({
        id: option,
        display: option,
        subtext: option === structured?.outputStyle ? 'current' : undefined,
        icon: 'cmd'
      }));
  }, [commandArgs, structured?.outputStyle]);

  const parsed = React.useMemo<ParsedStatus>(() => {
    const base: ParsedStatus = { ...status };
    if (scraped) {
      base.model = scraped.model;
      base.contextInfo = scraped.contextInfo;
    } else if ((agentType === 'pi' || agentType === 'kimi') && structured?.model) {
      base.model = aliasLabel(structured.model, currentModel?.provider);
    } else if (structured?.model) {
      const pm = prettyModel(structured.model);
      if (pm.model && (agentType !== 'codex' || !base.model)) base.model = pm.model;
      if (!base.contextInfo && pm.contextInfo) base.contextInfo = pm.contextInfo;
    }
    if (agentType === 'claude') base.mode = liveMode;
    else if (agentType !== 'codex' && !base.mode && structured) base.mode = prettyMode(structured.permissionMode ?? structured.mode);
    const compactAt = agentType === 'claude' ? structured?.compactAt : undefined;
    if (compactAt && structured?.contextTokens != null) {
      base.progress = Math.min(100, Math.round((structured.contextTokens / compactAt) * 100));
      base.contextInfo = windowLabel(structured.compactWindow ?? compactAt);
    } else if (structured?.contextPercent != null) {
      base.progress = Math.min(100, Math.round(structured.contextPercent));
      base.contextInfo = structured.contextWindow ? windowLabel(structured.contextWindow) : base.contextInfo;
    } else if (base.progress == null && structured?.contextTokens != null && (agentType !== 'codex' || structured.contextWindow)) {
      const win = structured.contextWindow ?? (is1M ? 1_000_000 : 200_000);
      base.progress = Math.min(100, Math.round((structured.contextTokens / win) * 100));
      if (!base.contextInfo) base.contextInfo = windowLabel(win);
    }
    if (base.progress != null && structured?.contextTokens != null) base.contextTokens = structured.contextTokens;
    return base;
  }, [status, scraped, structured, is1M, agentType, currentModel, liveMode]);

  const effort = status.effort ?? structured?.effort ?? '';
  const { label: orchLabel, run: orchRun } = useOrchCoordinator(tileId);

  const claudeState = agentType === 'claude' ? structured : null;
  const shells = claudeState?.shells ?? [];
  const liveAgents = claudeState?.subagents ?? [];
  const endedShells = claudeState?.endedShells;
  const endedAgents = claudeState?.endedAgents;
  const tasksTile = tasksInTile();
  const workerCount = tasksTile ? (orchRun?.runningDispatches ?? 0) : 0;

  const autoOpenTasks = () => {
    if (getTasksAuto() && tasksInTile()) requestTasksTile(tileId, false);
  };

  // Keyed on ids and ends: the report object is rebuilt on every poll even when nothing changed.
  const shellsKey = JSON.stringify([shells.map((s) => s.id), endedShells?.map((s) => [s.id, s.status])]);
  const agentsKey = JSON.stringify([liveAgents.map((a) => [a.id, a.label, a.tokens, a.activity]), endedAgents?.map((a) => [a.id, a.status])]);
  React.useEffect(() => {
    if (reportShells(tileId, shells, endedShells)) autoOpenTasks();
  }, [tileId, shellsKey]);
  React.useEffect(() => {
    if (reportAgents(tileId, liveAgents, endedAgents)) autoOpenTasks();
  }, [tileId, agentsKey]);
  const prevWorkers = React.useRef(workerCount);
  React.useEffect(() => {
    if (workerCount > prevWorkers.current) autoOpenTasks();
    prevWorkers.current = workerCount;
  }, [workerCount]);

  const submit = (text: string, images: string[]): Promise<void> => {
    setPending((n) => n + 1);
    const task = sendChainRef.current
      .then(() => sendDraft({ text, images }))
      .finally(() => setPending((n) => n - 1));
    sendChainRef.current = task.catch(() => undefined);
    return task;
  };

  const escape = () => {
    send('\x1b');
    return true;
  };

  const rewind = () => {
    if (typeof structured?.dialog !== 'boolean' || structured.status !== 'idle') return false;
    sendChainRef.current = sendChainRef.current
      .then(() => sendDraft({ text: '/rewind', images: [] }))
      .catch(() => undefined);
    return true;
  };

  const pickPiModel = (entry: { id: string; provider: string }) => {
    void sendDraft({ text: `/model ${entry.provider}/${entry.id}`, images: [] });
  };

  const pickPiEffort = (level: string) => {
    void sendDraft({ text: `/panorama-effort ${level}`, images: [] });
  };

  const pickPiContext = (tokens: number) => {
    void sendDraft({ text: `/panorama-context ${tokens}`, images: [] });
  };

  const pickKimiModel = (entry: { id: string }) => {
    applyKimiModel(entry.id);
  };

  const pickKimiEffort = (level: string) => {
    void sendDraft({ text: `/effort ${level}`, images: [] });
  };

  const source: PromptBarSource = {
    identity: { tileId, kind: agentType ?? 'claude' },
    state: {
      placeholder: PLACEHOLDER[agentType ?? 'default'],
      hint: 'Enter send - Shift+Enter newline - Tab terminal',
      sendingCount: pending,
      ghost: liveSuggestion,
      hidden,
      restoreAvailable: manualHide && !questionMode,
      hideActive: Boolean(agentType) && active,
      tabToBar: Boolean(agentType) && active && !hidden,
      restoreOnEscape: true,
      suggestInline: agentType === 'claude' || agentType === 'kimi',
      overlay: agentType ? { gridRows, inputTop } : undefined,
      draftKey: agentType ? draftKey(tileId) : null,
      historyKey: HISTORY_KEY,
      argCommands: commandArgs,
      suggest: { slash: fetchSlash, model: fetchModels, effort: fetchEfforts, arg: fetchArgs },
      effortOptions: agentType === 'claude'
        ? efforts.map((l) => ({ id: l.id, label: l.id, description: effortDesc(l, currentEntry), color: l.color }))
        : undefined,
      currentEffort: effort,
      modelButtonLabel: agentType === 'claude' ? modelLabel(currentEntry, is1M) : undefined,
      modelCatalog: agentType === 'claude' ? modelCatalog : undefined,
      currentModelId: agentType === 'claude' ? currentModelId : undefined,
      statusMode: parsed.mode,
      statusModel: parsed.model ? { label: parsed.model, context: parsed.contextInfo } : undefined,
      statusFocus: parsed.focused,
      subagents: agentType === 'claude' ? structured?.subagents ?? [] : undefined,
      viewingSubagent: agentType === 'claude' ? structured?.viewing ?? '' : undefined,
      shells: agentType === 'claude' ? shells : undefined,
      taskCount: tasksTile ? shells.length + liveAgents.length + workerCount : undefined,
      progress: parsed.progress,
      contextTokens: parsed.contextTokens,
      costUsd: structured?.costUsd,
      accounts: undefined,
      currentAccount: null,
      extrasVisible: agentType === 'claude' && orchLabel != null
    },
    actions: {
      submit,
      escape,
      rewind,
      sigint: () => send('\x03'),
      cyclePermission: () => send('\x1b[Z'),
      focusOutside: focusTerminal,
      hideToggle: () => setManualHide((prev) => !prev),
      restore: () => setManualHide(false),
      setModel: (id: string) => {
        void sendDraft({ text: `/model ${id}`, images: [] });
      },
      setFast: () => {
        void sendDraft({ text: '/fast', images: [] });
      },
      setEffort: (id: string) => {
        void sendDraft({ text: `/effort ${id}`, images: [] });
      },
      viewSubagent,
      openTasks: () => requestTasksTile(tileId),
      modelSubmitOverride: agentType === 'kimi' ? applyKimiModel : undefined,
      onShiftPx
    }
  };

  return {
    source,
    visible,
    agentType,
    piModels,
    parsedModel: structured?.model ?? parsed.model,
    effort,
    structuredEfforts: structured?.efforts,
    contextWindow: structured?.contextWindow,
    pickPi: { model: pickPiModel, effort: pickPiEffort, context: pickPiContext },
    pickKimi: { model: pickKimiModel, effort: pickKimiEffort }
  };
};