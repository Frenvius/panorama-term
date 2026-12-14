import React from 'react';
import { Brain, Sparkles, ChevronDown } from 'lucide-react';

import Shells from './Shells';
import OrchChip from './OrchChip';
import Suggest from './Suggest';
import Subagents from './Subagents';
import ModelMenu from './ModelMenu';
import AccountMenu from './AccountMenu';
import PiActions from './PiActions';
import Magnifier from './Magnifier';
import OrchToggle from './OrchToggle';
import ClaudeLogo from '~/components/commons/ClaudeLogo';
import { getTasksAuto, reportAgents, reportShells, requestTasksTile, tasksInTile } from '~/usecase/util/bgTasks';
import { getPref, setPref, removePref } from '~/usecase/util/prefs';
import { subscribePromptRestore } from '~/usecase/util/promptRestore';
import { KimiLogo, PiLogo, CodexLogo, OpenCodeLogo, AntigravityLogo, GenericAgentLogo } from '~/components/commons/AgentIcons';
import { writeTempImage } from '~/adapter/clipboard/clipboard.client';
import { visibleModels, rememberProviders, getHiddenProviders, AGENT_PROVIDERS_EVENT } from '~/usecase/util/agentProviders';
import { submitPtyMessage } from '~/adapter/pty/sidecar.client';
import { useOrchCoordinator } from '~/usecase/hooks/useOrchCoordinator';
import { findModel, effortDesc, contextLabel, modelEfforts, hasOptional1M } from './model';
import { NO_MATCH, modeKey, trackMode, inputTopRow, readFooter, slashScore, hasAgentUi, aliasLabel, prettyMode, prettyModel, declaredAgent, readInputText, type ModeTrack, type AgentType, countFrameInputChars, countInputImages, parseStatusLines, parseCodexFooter, detectAgentIdentity, detectSuggestTrigger } from './parse';
import { BPM_END, draftKey, BPM_START, HISTORY_KEY, DOUBLE_ESC_MS, EFFORT_LEVELS, CLAUDE_MODELS, KIMI_SLASH_COMMANDS, CLAUDE_SLASH_COMMANDS, CODEX_SLASH_COMMANDS, FALLBACK_MODEL_CATALOG, ANTIGRAVITY_SLASH_COMMANDS } from './constants';
import { cloneDraft, removeChip, EMPTY_DRAFT, partsToDraft, draftToParts, isDraftEmpty, renderEditor, replaceEditor, getCaretOffset, setCaretOffset, serializeEditor, placeCaretAtEnd, consolidateParts, draftToSendParts, insertPartsAtCaret, isCaretOnLastLine, isCaretOnFirstLine } from './editor';

import type { AgentSlashCommand } from './constants';
import type { AgentModel, ClaudeState, AgentCommand, CatalogModel } from '~/domain/interfaces/pty.interface';
import { coverLayout } from './cover';
import type { ContentPart, ParsedStatus, SuggestTrigger, AgentBarProps, PromptSuggestion, AgentSuggestHandle } from './types';

import styles from './styles.module.scss';

const MODE_CLASS: Record<string, string> = {
  plan: styles.modePlan,
  auto: styles.modeAuto,
  bypass: styles.modeBypass,
  accept: styles.modeAccept,
  default: ''
};

const loadHistory = (): ContentPart[][] => {
  try {
    const raw = getPref(HISTORY_KEY);
    const arr = raw ? JSON.parse(raw) : [];
    return Array.isArray(arr) ? arr.filter((e) => Array.isArray(e)) : [];
  } catch {
    return [];
  }
};

const historyKey = (draft: { text: string }): string => draft.text.trim();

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

const progressColor = (p: number): string =>
  p > 30 ? '#ef4444' : p >= 20 ? '#f97316' : p >= 15 ? '#eab308' : '#22c55e';

const windowLabel = (tokens: number): string => (tokens >= 1_000_000 ? '1M' : `${Math.round(tokens / 1000)}k`);

const formatCost = (v: number): string => {
  if (v > 0 && v < 0.01) return '<$0.01';
  if (v >= 1000) return `$${(v / 1000).toFixed(1)}k`;
  return `$${v.toFixed(2)}`;
};

const matchCatalogId = (catalog: CatalogModel[], raw: string | undefined): string =>
  raw ? (findModel(catalog, raw.toLowerCase())?.id ?? '') : '';

const modelLabel = (entry: CatalogModel | undefined, is1M: boolean): string => {
  if (!entry) return 'Model';
  const context = contextLabel(entry, is1M);
  return context ? `${entry.name} · ${context}` : entry.name;
};

type UndoSnap = { text: string; images: string[]; caret: number };

const sameSnap = (a: UndoSnap, b: UndoSnap): boolean =>
  a.text === b.text && a.images.length === b.images.length && a.images.every((p, i) => p === b.images[i]);

const clipboardImages = (e: React.ClipboardEvent): Blob[] => {
  const out: Blob[] = [];
  const items = e.clipboardData?.items;
  if (!items) return out;
  for (const item of Array.from(items)) {
    if (item.kind === 'file' && item.type.startsWith('image/')) {
      const file = item.getAsFile();
      if (file) out.push(file);
    }
  }
  return out;
};

const AgentBar = ({ tileId, cwd, sessionId, active, send, getLines, getFrame, getStructured, focusTerminal, onAgentActive, onShiftPx }: AgentBarProps) => {
  const [agentType, setAgentType] = React.useState<AgentType | null>(null);
  const [hiddenProviders, setHiddenProviders] = React.useState(getHiddenProviders);
  const [draft, setDraft] = React.useState(EMPTY_DRAFT);
  const [history, setHistory] = React.useState<ContentPart[][]>(() => loadHistory());
  const [suggest, setSuggest] = React.useState<SuggestTrigger>(null);
  const [status, setStatus] = React.useState<ParsedStatus>({});
  const [scraped, setScraped] = React.useState<{ model: string; contextInfo?: string } | null>(null);
  const [structured, setStructured] = React.useState<ClaudeState | null>(null);
  const [liveMode, setLiveMode] = React.useState<string | undefined>(undefined);
  const [questionMode, setQuestionMode] = React.useState(false);
  const [manualHide, setManualHide] = React.useState(false);
  const [pending, setPending] = React.useState(0);
  const [modelMenu, setModelMenu] = React.useState(false);
  const [effortMenu, setEffortMenu] = React.useState(false);
  const [shellsOpen, setShellsOpen] = React.useState(false);
  const [preview, setPreview] = React.useState<string | null>(null);
  const [spentSuggestion, setSpentSuggestion] = React.useState('');
  const [inputTop, setInputTop] = React.useState<number | null>(null);

  const barRef = React.useRef<HTMLDivElement>(null);
  const contentRef = React.useRef<HTMLDivElement>(null);
  const [coverSize, setCoverSize] = React.useState({ tile: 0, natural: 0 });
  const [gridRows, setGridRows] = React.useState(0);

  const editorRef = React.useRef<HTMLDivElement>(null);
  const modelRef = React.useRef<HTMLDivElement>(null);
  const effortRef = React.useRef<HTMLDivElement>(null);
  const suggestRef = React.useRef<AgentSuggestHandle>(null);
  const historyRef = React.useRef<ContentPart[][]>(history);
  const histIdxRef = React.useRef<number | null>(null);
  const histDraftRef = React.useRef(cloneDraft(EMPTY_DRAFT));
  const lastSentRef = React.useRef(cloneDraft(EMPTY_DRAFT));
  const draftRef = React.useRef(cloneDraft(EMPTY_DRAFT));
  const silentRef = React.useRef(false);
  const undoRef = React.useRef<UndoSnap[]>([]);
  const redoRef = React.useRef<UndoSnap[]>([]);
  const prevSnapRef = React.useRef<UndoSnap>({ text: '', images: [], caret: 0 });
  const lastInputTypeRef = React.useRef('');
  const imgSeqRef = React.useRef(0);
  const sendChainRef = React.useRef<Promise<void>>(Promise.resolve());
  const hydratedDraftTileRef = React.useRef<string | null>(null);
  const pendingRewoundRef = React.useRef<string | null>(null);
  const lastEscAtRef = React.useRef(0);
  const seenRef = React.useRef(false);
  const lastSeenRef = React.useRef(0);
  const lastLinesRef = React.useRef<string[] | null>(null);
  const lastPresentRef = React.useRef(false);
  const barOpenRef = React.useRef<boolean | null>(null);
  const activeRef = React.useRef(active);
  const agentTypeRef = React.useRef<AgentType | null>(null);
  historyRef.current = history;
  draftRef.current = draft;
  activeRef.current = active;
  agentTypeRef.current = agentType;

  const agentPresent = agentType !== null;
  const isEmpty = isDraftEmpty(draft);
  const hidden = questionMode || manualHide;
  const liveSuggestion = agentType === 'claude' ? structured?.suggestion ?? '' : '';
  const ghost = isEmpty && liveSuggestion !== spentSuggestion ? liveSuggestion : '';

  const liveSnap = (): UndoSnap => {
    const el = editorRef.current;
    return {
      text: draftRef.current.text,
      images: [...draftRef.current.images],
      caret: el ? getCaretOffset(el) ?? draftRef.current.text.length : draftRef.current.text.length
    };
  };

  const checkpoint = () => {
    const live = liveSnap();
    const stack = undoRef.current;
    if (stack.length === 0 || !sameSnap(stack[stack.length - 1], live)) stack.push(live);
    if (stack.length > 50) stack.shift();
  };

  const syncFromEditor = () => {
    const el = editorRef.current;
    if (!el) return;
    const next = serializeEditor(el);
    setDraft(next);
    draftRef.current = next;
    prevSnapRef.current = liveSnap();
    lastInputTypeRef.current = '';
  };

  const renderAndFocus = (next: { text: string; images: string[] }, focus = true) => {
    const el = editorRef.current;
    if (!el) return;
    renderEditor(el, next);
    if (focus) {
      el.focus({ preventScroll: true });
      placeCaretAtEnd(el);
    }
    draftRef.current = next;
  };

  const applyDraft = (next: { text: string; images: string[] }) => {
    const el = editorRef.current;
    if (!el) return;
    silentRef.current = true;
    replaceEditor(el, next);
    silentRef.current = false;
    draftRef.current = next;
    prevSnapRef.current = { text: next.text, images: [...next.images], caret: next.text.length };
    lastInputTypeRef.current = '';
  };

  const commitDraft = (next: { text: string; images: string[] }) => {
    checkpoint();
    redoRef.current = [];
    applyDraft(next);
  };

  const restoreSnap = (snap: UndoSnap) => {
    const el = editorRef.current;
    if (!el) return;
    const next = { text: snap.text, images: [...snap.images] };
    setDraft(next);
    applyDraft(next);
    setCaretOffset(el, snap.caret);
    prevSnapRef.current = snap;
    histIdxRef.current = null;
    setSuggest(null);
  };

  const doUndo = () => {
    const live = liveSnap();
    const stack = undoRef.current;
    let snap = stack.pop();
    while (snap && sameSnap(snap, live)) snap = stack.pop();
    if (!snap) return;
    redoRef.current.push(live);
    restoreSnap(snap);
  };

  const doRedo = () => {
    const snap = redoRef.current.pop();
    if (!snap) return;
    undoRef.current.push(liveSnap());
    restoreSnap(snap);
  };

  const undoFnRef = React.useRef({ undo: doUndo, redo: doRedo });
  undoFnRef.current = { undo: doUndo, redo: doRedo };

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
  const argCommands = React.useMemo(() => Object.keys(commandArgs ?? {}), [commandArgs]);

  React.useEffect(() => {
    const sync = () => setHiddenProviders(getHiddenProviders());
    window.addEventListener(AGENT_PROVIDERS_EVENT, sync);
    return () => window.removeEventListener(AGENT_PROVIDERS_EVENT, sync);
  }, []);

  React.useEffect(() => {
    if (catalog) rememberProviders(catalog.map((entry) => entry.provider));
  }, [catalog]);

  const acceptGhost = () => {
    const next = { text: ghost, images: [] };
    setSpentSuggestion(ghost);
    setDraft(next);
    commitDraft(next);
  };

  const applyRewoundPrompt = (text: string) => {
    const next = { text, images: [] };
    histIdxRef.current = null;
    setSuggest(null);
    setDraft(next);
    commitDraft(next);
  };

  const receiveRewoundPrompt = (text: string) => {
    if (!editorRef.current || manualHide) {
      send(`${BPM_START}${text}${BPM_END}`);
      return;
    }
    if (questionMode) {
      pendingRewoundRef.current = text;
      return;
    }
    applyRewoundPrompt(text);
  };

  const receiveRewoundPromptRef = React.useRef(receiveRewoundPrompt);
  receiveRewoundPromptRef.current = receiveRewoundPrompt;

  React.useEffect(
    () => subscribePromptRestore(tileId, (text) => receiveRewoundPromptRef.current(text)),
    [tileId]
  );

  React.useEffect(() => {
    const text = pendingRewoundRef.current;
    if (questionMode || text === null) return;
    pendingRewoundRef.current = null;
    applyRewoundPrompt(text);
  }, [questionMode]);

  const piModels = React.useMemo(
    () => visibleModels(catalog ?? [], hiddenProviders),
    [catalog, hiddenProviders]
  );

  const onAgentActiveRef = React.useRef(onAgentActive);
  onAgentActiveRef.current = onAgentActive;

  React.useEffect(() => {
    onAgentActiveRef.current?.(agentType);
  }, [agentType]);

  React.useEffect(() => {
    if (agentPresent) {
      if (hydratedDraftTileRef.current === tileId) {
        renderAndFocus(draftRef.current, false);
        return;
      }
      hydratedDraftTileRef.current = tileId;
      let restored = cloneDraft(EMPTY_DRAFT);
      try {
        const raw = getPref(draftKey(tileId));
        const parsed = raw ? JSON.parse(raw) : null;
        if (parsed && typeof parsed.text === 'string') {
          restored = { text: parsed.text, images: Array.isArray(parsed.images) ? parsed.images : [] };
        }
      } catch {
        restored = cloneDraft(EMPTY_DRAFT);
      }
      setDraft(restored);
      setSuggest(null);
      histIdxRef.current = null;
      histDraftRef.current = cloneDraft(EMPTY_DRAFT);
      undoRef.current = [];
      redoRef.current = [];
      prevSnapRef.current = { text: restored.text, images: [...restored.images], caret: restored.text.length };
      lastInputTypeRef.current = '';
      renderAndFocus(restored, activeRef.current && (restored.text.length > 0 || restored.images.length > 0));
    } else {
      setStatus({});
      setScraped(null);
      setStructured(null);
      setQuestionMode(false);
      setManualHide(false);
    }
  }, [agentPresent, tileId]);

  React.useEffect(() => {
    if (!agentType) return;
    if (isDraftEmpty(draft)) {
      try {
        removePref(draftKey(tileId));
      } catch {
        void 0;
      }
      return;
    }
    const t = setTimeout(() => {
      try {
        setPref(draftKey(tileId), JSON.stringify({ text: draft.text, images: draft.images }));
      } catch {
        void 0;
      }
    }, 500);
    return () => clearTimeout(t);
  }, [draft, agentType, tileId]);

  React.useEffect(() => {
    if (!active) {
      barOpenRef.current = null;
      return;
    }
    const barOpen = agentType && !hidden;
    if (barOpenRef.current === barOpen) return;
    barOpenRef.current = barOpen;
    const el = editorRef.current;
    if (barOpen && el) {
      el.focus({ preventScroll: true });
      placeCaretAtEnd(el);
      return;
    }
    focusTerminal();
  }, [active, agentType, hidden, focusTerminal]);

  React.useEffect(() => {
    if (!agentType || !active) return;
    const onKey = (e: KeyboardEvent) => {
      if (!e.ctrlKey || e.shiftKey || e.metaKey || e.altKey) return;
      if (e.key !== 'g' && e.key !== 'G') return;
      e.preventDefault();
      e.stopPropagation();
      setManualHide((prev) => !prev);
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [agentType, active]);

  React.useEffect(() => {
    if (!agentType || !active || hidden) return;
    const onTab = (e: KeyboardEvent) => {
      if (e.key !== 'Tab' || e.shiftKey || e.ctrlKey || e.metaKey || e.altKey) return;
      if (!document.hasFocus() || document.activeElement === editorRef.current) return;
      e.preventDefault();
      e.stopPropagation();
      const el = editorRef.current;
      if (el) {
        el.focus({ preventScroll: true });
        placeCaretAtEnd(el);
      }
    };
    window.addEventListener('keydown', onTab, true);
    return () => window.removeEventListener('keydown', onTab, true);
  }, [agentType, active, hidden]);

  React.useEffect(() => {
    if (!agentType) return;
    const el = editorRef.current;
    if (!el) return;
    const onBeforeInput = (e: Event) => {
      const t = (e as InputEvent).inputType;
      if (t === 'historyUndo') {
        e.preventDefault();
        undoFnRef.current.undo();
      } else if (t === 'historyRedo') {
        e.preventDefault();
        undoFnRef.current.redo();
      }
    };
    el.addEventListener('beforeinput', onBeforeInput);
    return () => el.removeEventListener('beforeinput', onBeforeInput);
  }, [agentType]);

  React.useEffect(() => {
    if (!modelMenu && !effortMenu) return;
    const onDown = (e: MouseEvent) => {
      if (!modelRef.current?.contains(e.target as Node)) setModelMenu(false);
      if (!effortRef.current?.contains(e.target as Node)) setEffortMenu(false);
    };
    window.addEventListener('mousedown', onDown, true);
    return () => window.removeEventListener('mousedown', onDown, true);
  }, [modelMenu, effortMenu]);

  const persistHistory = (next: { text: string; images: string[] }) => {
    const key = historyKey(next);
    if (!key && next.images.length === 0) return;
    const parts = draftToParts(next);
    const current = loadHistory();
    const updated = [...current.filter((e) => historyKey(partsToDraft(e)) !== key), parts].slice(-50);
    try {
      setPref(HISTORY_KEY, JSON.stringify(updated));
    } catch {
      void 0;
    }
    setHistory(updated);
  };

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

  const handleSend = () => {
    const live = draftRef.current;
    if (isDraftEmpty(live)) return;
    const submission = cloneDraft(live);
    persistHistory(submission);
    lastSentRef.current = cloneDraft(submission);
    histIdxRef.current = null;
    histDraftRef.current = cloneDraft(EMPTY_DRAFT);
    setSuggest(null);
    setSpentSuggestion(liveSuggestion);
    try {
      removePref(draftKey(tileId));
    } catch {
      void 0;
    }
    setDraft(cloneDraft(EMPTY_DRAFT));
    commitDraft(cloneDraft(EMPTY_DRAFT));
    setPending((n) => n + 1);
    sendChainRef.current = sendChainRef.current
      .then(() => sendDraft(submission))
      .catch((err) => {
        console.error('[agentbar] send failed', err, readInputText(getLines()));
        if (!isDraftEmpty(draftRef.current)) return;
        const restored = cloneDraft(submission);
        setDraft(restored);
        commitDraft(restored);
      })
      .finally(() => setPending((n) => n - 1));
  };

  const handleInput = (e: React.FormEvent<HTMLDivElement>) => {
    const el = editorRef.current;
    if (!el || silentRef.current) return;
    const next = serializeEditor(el);
    const ev = e.nativeEvent as InputEvent;
    const inputType = ev.inputType ?? '';
    const prev = prevSnapRef.current;
    const wordBreak = inputType === 'insertText' && /\s/.test(ev.data ?? '') && !/\s$/.test(prev.text);
    const lineBreak = inputType === 'insertLineBreak' || inputType === 'insertParagraph';
    if (inputType !== lastInputTypeRef.current || wordBreak || lineBreak) checkpoint();
    lastInputTypeRef.current = inputType;
    redoRef.current = [];
    setDraft(next);
    draftRef.current = next;
    prevSnapRef.current = liveSnap();
    histIdxRef.current = null;
    if (!next.text.startsWith('/')) {
      setSuggest(null);
      return;
    }
    const caret = getCaretOffset(el) ?? next.text.length;
    setSuggest(detectSuggestTrigger(next.text, caret, argCommands));
  };

  const handleEditorClick = (e: React.MouseEvent<HTMLDivElement>) => {
    const target = e.target as HTMLElement;
    const removeBtn = target.closest('[data-imgremove]');
    if (removeBtn) {
      e.preventDefault();
      e.stopPropagation();
      const chip = removeBtn.closest('[data-imgpath]');
      const el = editorRef.current;
      if (chip && el) {
        checkpoint();
        redoRef.current = [];
        removeChip(el, chip);
        syncFromEditor();
      }
      return;
    }
    const chip = target.closest('[data-imgpath]') as HTMLElement | null;
    if (chip?.dataset.imgpath) {
      e.stopPropagation();
      setPreview(chip.dataset.imgpath);
    }
  };

  const handlePaste = async (e: React.ClipboardEvent<HTMLDivElement>) => {
    const blobs = clipboardImages(e);
    const fallback = (e.clipboardData?.getData('text/plain') ?? '').trim();
    e.preventDefault();

    const saved = (() => {
      const sel = window.getSelection();
      if (!sel || sel.rangeCount === 0) return null;
      const r = sel.getRangeAt(0);
      const el = editorRef.current;
      if (!el || !el.contains(r.startContainer)) return null;
      return r.cloneRange();
    })();

    const paths: string[] = [];
    for (const blob of blobs) {
      try {
        imgSeqRef.current += 1;
        paths.push(await writeTempImage(blob, `${Date.now()}_${imgSeqRef.current}`));
      } catch {
        void 0;
      }
    }
    const text = blobs.length === 0 ? fallback : '';

    const el = editorRef.current;
    if (!el) return;
    el.focus({ preventScroll: true });
    if (saved && el.contains(saved.startContainer)) {
      const sel = window.getSelection();
      sel?.removeAllRanges();
      sel?.addRange(saved);
    } else {
      placeCaretAtEnd(el);
    }

    const existing = draftRef.current.images.length;
    if (text || paths.length > 0) {
      checkpoint();
      redoRef.current = [];
      insertPartsAtCaret(el, text, paths, existing + 1);
    }
    syncFromEditor();
    histIdxRef.current = null;

    const cur = draftRef.current;
    if (cur.text.startsWith('/')) setSuggest(detectSuggestTrigger(cur.text, getCaretOffset(el) ?? cur.text.length, argCommands));
    else setSuggest(null);
  };

  const fetchSlash = React.useCallback((query: string): PromptSuggestion[] => {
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

  const fetchModels = React.useCallback((query: string): PromptSuggestion[] => {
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

  const fetchEfforts = React.useCallback((query: string): PromptSuggestion[] => {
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

  const argCommand = suggest?.kind === 'arg' ? suggest.command : '';

  const fetchArgs = React.useCallback((query: string): PromptSuggestion[] => {
    const q = query.toLowerCase();
    return (commandArgs?.[argCommand] ?? [])
      .filter((option) => option.toLowerCase().includes(q))
      .map((option) => ({
        id: option,
        display: option,
        subtext: option === structured?.outputStyle ? 'current' : undefined,
        icon: 'cmd'
      }));
  }, [commandArgs, argCommand, structured?.outputStyle]);

  const onSlashSelect = (item: PromptSuggestion, submit?: boolean) => {
    const name = item.display;
    const inline = agentType === 'claude' || agentType === 'kimi';
    const hasArgs = argCommands.includes(name);
    const noSubmit = (name === '/model' && inline) || (name === '/effort' && inline) || hasArgs || item.takesArg === true;
    const doSubmit = submit && !noSubmit;
    const next = { text: name + (doSubmit ? '' : ' '), images: [] };
    setDraft(next);
    commitDraft(next);
    if (name === '/model' && inline) setSuggest({ kind: 'model', query: '' });
    else if (name === '/effort' && inline) setSuggest({ kind: 'effort', query: '' });
    else if (hasArgs) setSuggest({ kind: 'arg', query: '', command: name });
    else setSuggest(null);
    if (doSubmit) void handleSend();
  };

  const onArgSelect = (item: PromptSuggestion, submit?: boolean) => {
    const next = { text: `${argCommand} ${item.display}`, images: [] };
    setDraft(next);
    commitDraft(next);
    setSuggest(null);
    if (submit) void handleSend();
  };

  const onEffortSelect = (item: PromptSuggestion, submit?: boolean) => {
    const next = { text: `/effort ${item.display}`, images: [] };
    setDraft(next);
    commitDraft(next);
    setSuggest(null);
    if (submit) void handleSend();
  };

  const onModelSelect = (item: PromptSuggestion, submit?: boolean) => {
    if (agentType === 'kimi' && submit) {
      setDraft(cloneDraft(EMPTY_DRAFT));
      commitDraft(cloneDraft(EMPTY_DRAFT));
      setSuggest(null);
      applyKimiModel(item.id);
      return;
    }
    const next = { text: `/model ${item.display}`, images: [] };
    setDraft(next);
    commitDraft(next);
    setSuggest(null);
    if (submit) void handleSend();
  };

  const onModelHighlight = (item: PromptSuggestion) => {
    const next = { text: `/model ${item.display}`, images: [] };
    setDraft(next);
    applyDraft(next);
  };

  const stepHistory = (dir: -1 | 1): boolean => {
    const el = editorRef.current;
    if (!el) return false;
    const hist = historyRef.current;
    if (dir === -1) {
      if (hist.length === 0 || !isCaretOnFirstLine(el)) return false;
      if (histIdxRef.current == null) {
        histDraftRef.current = cloneDraft(draftRef.current);
        histIdxRef.current = hist.length - 1;
      } else if (histIdxRef.current > 0) {
        histIdxRef.current--;
      }
      const next = partsToDraft(hist[histIdxRef.current] ?? []);
      setDraft(next);
      commitDraft(next);
      setSuggest(null);
      return true;
    }
    if (histIdxRef.current == null || !isCaretOnLastLine(el)) return false;
    if (histIdxRef.current < hist.length - 1) {
      histIdxRef.current++;
      const next = partsToDraft(hist[histIdxRef.current] ?? []);
      setDraft(next);
      commitDraft(next);
    } else {
      histIdxRef.current = null;
      const restored = cloneDraft(histDraftRef.current);
      setDraft(restored);
      commitDraft(restored);
    }
    setSuggest(null);
    return true;
  };

  const handleEscape = () => {
    const now = Date.now();
    const doubleEsc = now - lastEscAtRef.current < DOUBLE_ESC_MS;
    lastEscAtRef.current = doubleEsc ? 0 : now;
    if (doubleEsc && typeof structured?.dialog === 'boolean' && structured.status === 'idle') {
      sendChainRef.current = sendChainRef.current
        .then(() => sendDraft({ text: '/rewind', images: [] }))
        .catch(() => undefined);
      return;
    }
    send('\x1b');
    if (isDraftEmpty(draftRef.current) && !isDraftEmpty(lastSentRef.current)) {
      const restored = cloneDraft(lastSentRef.current);
      setDraft(restored);
      histIdxRef.current = null;
      setSuggest(null);
      commitDraft(restored);
    }
  };

  const onKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
    const key = e.key.toLowerCase();
    if ((e.ctrlKey || e.metaKey) && !e.altKey && (key === 'z' || key === 'y')) {
      e.preventDefault();
      e.stopPropagation();
      if (key === 'y' || e.shiftKey) doRedo();
      else doUndo();
      return;
    }
    if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && key === 'c' && !window.getSelection()?.toString().trim()) {
      e.preventDefault();
      e.stopPropagation();
      send('\x03');
      return;
    }
    if (e.key === 'Tab' && e.shiftKey) {
      e.preventDefault();
      e.stopPropagation();
      send('\x1b[Z');
      return;
    }
    if (suggest && suggestRef.current?.handleKeyDown(e)) return;
    if (ghost && (e.key === 'Tab' || e.key === 'ArrowRight') && !e.ctrlKey && !e.metaKey && !e.altKey) {
      e.preventDefault();
      e.stopPropagation();
      acceptGhost();
      return;
    }
    if (e.key === 'Tab' && !e.ctrlKey && !e.metaKey && !e.altKey) {
      e.preventDefault();
      e.stopPropagation();
      focusTerminal();
      return;
    }
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      handleEscape();
      return;
    }
    if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing && e.nativeEvent.keyCode !== 229) {
      e.preventDefault();
      void handleSend();
      return;
    }
    if (e.key === 'ArrowUp' && !e.shiftKey && !e.metaKey && !e.ctrlKey && !suggest) {
      if (stepHistory(-1)) e.preventDefault();
      return;
    }
    if (e.key === 'ArrowDown' && !e.shiftKey && !e.metaKey && !e.ctrlKey && !suggest) {
      if (stepHistory(1)) e.preventDefault();
    }
  };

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
      if (structured.contextWindow) base.windowProgress = (structured.contextTokens / structured.contextWindow) * 100;
    } else if (structured?.contextPercent != null) {
      base.progress = Math.min(100, Math.round(structured.contextPercent));
      base.contextInfo = structured.contextWindow ? windowLabel(structured.contextWindow) : base.contextInfo;
    } else if (base.progress == null && structured?.contextTokens != null && (agentType !== 'codex' || structured.contextWindow)) {
      const win = structured.contextWindow ?? (is1M ? 1_000_000 : 200_000);
      base.progress = Math.min(100, Math.round((structured.contextTokens / win) * 100));
      if (!base.contextInfo) base.contextInfo = windowLabel(win);
    }
    return base;
  }, [status, scraped, structured, is1M, agentType, currentModel, liveMode]);

  const effort = status.effort ?? structured?.effort ?? '';
  const effortColor = EFFORT_LEVELS.find((l) => l.id === effort)?.color;

  const shells = agentType === 'claude' ? structured?.shells ?? [] : [];
  const liveAgents = agentType === 'claude' ? structured?.subagents ?? [] : [];
  // With a tasks tile the chip counts subagents too; the inline panel (also where no view has tasks tiles) lists shells only.
  const tasksTile = tasksInTile();
  const { label: orchLabel, run: orchRun } = useOrchCoordinator(tileId);
  // The tile also lists the workers of the runs this terminal coordinates.
  const workerCount = tasksTile ? (orchRun?.runningDispatches ?? 0) : 0;
  const taskCount = shells.length + (tasksTile ? liveAgents.length : 0) + workerCount;
  const hasOrchChip = agentType === 'claude' && orchLabel != null;
  const hasStatus = Boolean(parsed.model || parsed.mode || parsed.focused || parsed.progress != null || effort || structured?.costUsd != null || taskCount > 0 || hasOrchChip);

  React.useEffect(() => {
    if (!shells.length) setShellsOpen(false);
  }, [shells.length]);

  // Keyed on ids and ends: the report object is rebuilt on every poll even when nothing changed.
  const endedShells = agentType === 'claude' ? structured?.endedShells : undefined;
  const shellsKey = JSON.stringify([shells.map((s) => s.id), endedShells?.map((s) => [s.id, s.status])]);
  const endedAgents = agentType === 'claude' ? structured?.endedAgents : undefined;
  const agentsKey = JSON.stringify([liveAgents.map((a) => [a.id, a.label, a.tokens, a.activity]), endedAgents?.map((a) => [a.id, a.status])]);
  // A task that just started opens the tile when set to, without taking focus.
  const autoOpenTasks = () => {
    if (getTasksAuto() && tasksInTile()) requestTasksTile(tileId, false);
  };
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

  const suggestFetch = { arg: fetchArgs, slash: fetchSlash, model: fetchModels, effort: fetchEfforts };
  const suggestSelect = { arg: onArgSelect, slash: onSlashSelect, model: onModelSelect, effort: onEffortSelect };

  const toggleModelMenu = () => setModelMenu((o) => !o);
  const toggleEffortMenu = () => setEffortMenu((o) => !o);
  const toggleShells = () => {
    if (!tasksTile || !requestTasksTile(tileId)) setShellsOpen((o) => !o);
  };
  const restore = () => setManualHide(false);

  const focusEditor = (e: React.MouseEvent<HTMLDivElement>) => {
    const target = e.target as HTMLElement;
    if (target.closest('[data-imgpath]') || target.closest('[data-shells]') || target.closest('[data-orch-chip]') || target.closest(`.${styles.actions}`) || target.closest(`.${styles.editor}`)) return;
    const el = editorRef.current;
    if (el) {
      el.focus({ preventScroll: true });
      placeCaretAtEnd(el);
    }
  };

  const pickModel = (id: string) => {
    void sendDraft({ text: `/model ${id}`, images: [] });
    setModelMenu(false);
  };

  const toggleFast = () => {
    void sendDraft({ text: '/fast', images: [] });
    setModelMenu(false);
  };

  const pickPiModel = (entry: AgentModel) => {
    void sendDraft({ text: `/model ${entry.provider}/${entry.id}`, images: [] });
  };

  const pickPiEffort = (level: string) => {
    void sendDraft({ text: `/panorama-effort ${level}`, images: [] });
  };

  const pickPiContext = (tokens: number) => {
    void sendDraft({ text: `/panorama-context ${tokens}`, images: [] });
  };

  const pickKimiModel = (entry: AgentModel) => {
    applyKimiModel(entry.id);
  };

  const pickKimiEffort = (level: string) => {
    void sendDraft({ text: `/effort ${level}`, images: [] });
  };

  const piPick = { model: pickPiModel, effort: pickPiEffort, context: pickPiContext };
  const kimiPick = { model: pickKimiModel, effort: pickKimiEffort };

  const pickEffort = (id: string) => () => {
    void sendDraft({ text: `/effort ${id}`, images: [] });
    setEffortMenu(false);
  };

  const getAgentMetadata = () => {
    switch (agentType) {
      case 'antigravity':
        return {
          placeholder: 'Tell Antigravity what to do... (up-arrow history)',
          logo: <AntigravityLogo size={18} className={styles.agentIcon} />
        };
      case 'codex':
        return {
          placeholder: 'Tell Codex what to do... (/ commands, up-arrow history)',
          logo: <CodexLogo size={18} className={styles.agentIcon} />
        };
      case 'opencode':
        return {
          placeholder: 'Tell OpenCode what to do... (up-arrow history)',
          logo: <OpenCodeLogo size={18} className={styles.agentIcon} />
        };
      case 'pi':
        return {
          placeholder: 'Tell pi what to do... (up-arrow history)',
          logo: <PiLogo size={18} className={styles.agentIcon} />
        };
      case 'kimi':
        return {
          placeholder: 'Tell Kimi what to do... (/ commands, up-arrow history)',
          logo: <KimiLogo size={18} className={styles.agentIcon} />
        };
      case 'generic':
        return {
          placeholder: 'Tell Agent what to do... (up-arrow history)',
          logo: <GenericAgentLogo size={18} className={styles.agentIcon} />
        };
      case 'claude':
      default:
        return {
          placeholder: 'Tell Claude what to do... (/ commands, up-arrow history)',
          logo: <ClaudeLogo />
        };
    }
  };

  const meta = getAgentMetadata();
  const subagents = agentType === 'claude' ? structured?.subagents ?? [] : [];
  const viewing = agentType === 'claude' ? structured?.viewing ?? '' : '';
  const visibleBar = !!agentType && agentType !== 'opencode' && !hidden;
  const cover = coverLayout(coverSize.tile, coverSize.natural, gridRows, inputTop);
  const shiftPx = visibleBar ? cover.shiftPx : 0;

  React.useLayoutEffect(() => {
    const bar = barRef.current;
    const content = contentRef.current;
    const tile = bar?.parentElement;
    if (!visibleBar || !bar || !content || !tile) return;
    // Layout sizes (offsetHeight), not getBoundingClientRect: tiles are scaled by the canvas zoom,
    // while the terminal rows (TERM_ROW_PX) are counted in unscaled pixels.
    const measure = () => {
      const style = getComputedStyle(bar);
      const parts = Array.from(content.children) as HTMLElement[];
      const gaps = Math.max(0, parts.length - 1) * parseFloat(getComputedStyle(content).rowGap || '0');
      const stacked = parts.reduce((sum, part) => sum + part.offsetHeight, gaps);
      const natural = stacked + parseFloat(style.paddingTop) + parseFloat(style.paddingBottom) + parseFloat(style.borderTopWidth) + parseFloat(style.borderBottomWidth);
      const height = tile.offsetHeight;
      setCoverSize((prev) => prev.tile === height && prev.natural === natural ? prev : { tile: height, natural });
    };
    const observer = new ResizeObserver(measure);
    observer.observe(content);
    Array.from(content.children).forEach((part) => observer.observe(part));
    observer.observe(tile);
    measure();
    return () => observer.disconnect();
  }, [visibleBar]);

  React.useLayoutEffect(() => {
    onShiftPx?.(shiftPx);
  }, [onShiftPx, shiftPx]);

  React.useEffect(() => () => onShiftPx?.(0), [onShiftPx]);

  const barStyle = hidden ? { display: 'none' } : { minHeight: cover.minHeightPx ?? undefined };

  if (!agentType || agentType === 'opencode') return null;

  return (
    <>
      {manualHide && !questionMode && (
        <button className={styles.restore} title="Restore prompt (Ctrl+G)" onClick={restore}>
          {meta.logo}
        </button>
      )}
      <div
        ref={barRef}
        className={styles.bar}
        data-agent={agentType}
        style={barStyle}
        onClick={focusEditor}
      >
        <div ref={contentRef} className={styles.content}>
          <div className={styles.row}>
            <div className={styles.logo} aria-hidden="true">
              {meta.logo}
            </div>
            <div
              ref={editorRef}
              role="textbox"
              contentEditable
              spellCheck={false}
              aria-multiline="true"
              aria-label="Prompt input"
              className={styles.editor}
              suppressContentEditableWarning
              data-placeholder={ghost || meta.placeholder}
              data-empty={isEmpty ? 'true' : undefined}
              onInput={handleInput}
              onPaste={handlePaste}
              onClick={handleEditorClick}
              onKeyDown={onKeyDown}
            />
            {(agentType === 'pi' || agentType === 'kimi') && (
              <PiActions
                models={piModels}
                model={structured?.model ?? parsed.model}
                effort={effort}
                efforts={structured?.efforts}
                contextWindow={structured?.contextWindow}
                onPick={agentType === 'kimi' ? kimiPick : piPick}
              />
            )}
            {agentType === 'claude' && (
              <div className={styles.actions}>
                {efforts.length > 0 && (
                  <div className={styles.action} ref={effortRef}>
                    <button
                      type="button"
                      title={effort ? `Effort: ${effort}` : 'Set effort'}
                      className={styles.effort}
                      style={effortColor ? { color: effortColor } : undefined}
                      onClick={toggleEffortMenu}
                    >
                      <Brain size={14} />
                    </button>
                    {effortMenu && (
                      <div className={styles.menu}>
                        {efforts.map((l) => (
                          <button
                            key={l.id}
                            type="button"
                            style={{ color: l.color }}
                            onClick={pickEffort(l.id)}
                            className={l.id === effort ? `${styles.menuItem} ${styles.menuActive}` : styles.menuItem}
                          >
                            {l.id}
                            <span className={styles.menuSub}>{effortDesc(l, currentEntry)}</span>
                          </button>
                        ))}
                      </div>
                    )}
                  </div>
                )}
                <div className={styles.action} ref={modelRef}>
                  <button type="button" className={styles.model} title="Switch model" onClick={toggleModelMenu}>
                    {modelLabel(currentEntry, is1M)}
                    <ChevronDown size={11} />
                  </button>
                  {modelMenu && (
                    <ModelMenu catalog={modelCatalog} current={currentModelId} onFast={toggleFast} onPick={pickModel} />
                  )}
                </div>
                <OrchToggle tileId={tileId} cwd={cwd} />
              </div>
            )}
          </div>
          <div className={styles.bottom}>
            <div className={styles.hints}>
              {pending > 0
                ? pending > 1
                  ? `Sending prompt... ${pending - 1} queued`
                  : 'Sending prompt...'
                : suggest
                  ? 'Enter select & send - Tab complete - Esc close'
                  : ghost
                    ? 'Tab accept suggestion - Enter send - Shift+Enter newline'
                    : 'Enter send - Shift+Enter newline - Tab terminal'}
            </div>
            {(subagents.length > 0 || viewing) && <Subagents agents={subagents} viewing={viewing} onView={viewSubagent} />}
            {shells.length > 0 && <Shells open={shellsOpen} shells={shells} />}
            {hasStatus && (
              <div className={styles.footer}>
                {parsed.mode && (
                  <span className={`${styles.chip} ${styles.chipMode} ${MODE_CLASS[modeKey(parsed.mode)]}`}>
                    <Sparkles size={10} />
                    <span className={styles.chipLabel}>{parsed.mode}</span>
                  </span>
                )}
                {parsed.model && (
                  <span className={styles.chip}>
                    <span className={styles.chipLabel}>{parsed.model}</span>
                    {parsed.contextInfo && <span className={styles.chipSub}>{parsed.contextInfo}</span>}
                  </span>
                )}
                {effort && (
                  <span className={styles.chip} style={effortColor ? { color: effortColor } : undefined}>
                    <Brain size={9} />
                    <span className={styles.chipLabel}>{effort}</span>
                  </span>
                )}
                {parsed.focused && (
                  <span className={`${styles.chip} ${styles.chipFocus}`}>
                    <span className={styles.dot} />
                    <span className={styles.chipLabel}>focus</span>
                  </span>
                )}
                {taskCount > 0 && (
                  <button
                    type="button"
                    data-shells
                    aria-pressed={shellsOpen}
                    className={`${styles.chip} ${styles.chipShells}`}
                    title={tasksTile ? 'Show tasks' : shellsOpen ? 'Hide background shells' : 'Show background shells'}
                    onClick={toggleShells}
                  >
                    <span className={styles.shellDot} />
                    <span>{tasksTile ? (taskCount === 1 ? '1 task' : `${taskCount} tasks`) : shells.length === 1 ? '1 shell' : `${shells.length} shells`}</span>
                  </button>
                )}
                {agentType === 'claude' && <OrchChip tileId={tileId} />}
                {(agentType === 'claude' || agentType === 'codex' || agentType === 'antigravity') && (
                  <AccountMenu tileId={tileId} agent={agentType} />
                )}
                {(parsed.progress != null || structured?.costUsd != null) && (
                  <span className={styles.meter}>
                    {structured?.costUsd != null && (
                      <span className={`${styles.chip} ${styles.cost}`}>
                        <span className={styles.chipLabel}>{formatCost(structured.costUsd)}</span>
                      </span>
                    )}
                    {parsed.progress != null && (
                      <>
                        <span className={styles.track}>
                          <span
                            className={styles.fill}
                            style={{ width: `${Math.min(100, Math.max(0, parsed.progress))}%`, background: progressColor(parsed.windowProgress ?? parsed.progress) }}
                          />
                        </span>
                        <span className={styles.progressLabel}>{parsed.progress}%</span>
                      </>
                    )}
                  </span>
                )}
              </div>
            )}
          </div>
        </div>
        {suggest && (
          <Suggest
            ref={suggestRef}
            query={suggest.query}
            fetchFn={suggestFetch[suggest.kind]}
            onSelect={suggestSelect[suggest.kind]}
            onHighlight={suggest.kind === 'model' ? onModelHighlight : undefined}
            onClose={() => setSuggest(null)}
          />
        )}
      </div>
      {preview && <Magnifier path={preview} onClose={() => setPreview(null)} />}
    </>
  );
};

export default AgentBar;
