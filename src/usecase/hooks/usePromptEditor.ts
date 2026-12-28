import type { PromptBarSource } from '~/domain/interfaces/promptBar.interface';
import type { AgentSuggestHandle, ContentPart, DraftState, PromptSuggestion, SuggestTrigger } from '~/components/commons/PromptBar/types';

import React from 'react';
import { getCurrentWebview } from '@tauri-apps/api/webview';

import { useSharedDraft } from '~/usecase/hooks/useSharedDraft';
import { removeImageMarkers } from '~/usecase/util/imageMarkers';
import { getPref, removePref, setPref } from '~/usecase/util/prefs';
import { errorText, showToast } from '~/usecase/util/toasts';
import { readFileBytes } from '~/adapter/fs/fs.client';
import { readClipboardImages, writeTempImage } from '~/adapter/clipboard/clipboard.client';
import { detectSuggestTrigger } from '~/components/commons/PromptBar/suggestMatch';
import { DOUBLE_ESC_MS } from '~/components/commons/PromptBar/constants';
import {
  EMPTY_DRAFT,
  cloneDraft,
  getCaretOffset,
  insertPartsAtCaret,
  isCaretOnFirstLine,
  isCaretOnLastLine,
  isDraftEmpty,
  placeCaretAtEnd,
  removeChip,
  replaceEditor,
  serializeEditor,
  setCaretOffset,
  withImageMarkers,
  partsToDraft,
  draftToParts,
  renderEditor
} from '~/components/commons/PromptBar/editor';

export interface PromptEditorController {
  focus: (caretEnd: boolean) => void;
  setPromptText: (text: string, images?: string[]) => void;
  getPrompt: () => DraftState;
}

interface UsePromptEditorParams {
  source: PromptBarSource;
  editorRef: React.RefObject<HTMLDivElement | null>;
  controllerRef?: React.RefObject<PromptEditorController | null>;
  active?: boolean;
}

type UndoSnap = { text: string; images: string[]; caret: number };

const IMAGE_MIME: Record<string, string> = {
  png: 'image/png',
  jpg: 'image/jpeg',
  jpeg: 'image/jpeg',
  gif: 'image/gif',
  webp: 'image/webp',
  bmp: 'image/bmp',
  avif: 'image/avif'
};

const sameSnap = (a: UndoSnap, b: UndoSnap): boolean =>
  a.text === b.text && a.images.length === b.images.length && a.images.every((p, i) => p === b.images[i]);

const entryKey = (draft: { text: string }): string => draft.text.trim();

const loadHistory = (key: string): ContentPart[][] => {
  try {
    const raw = getPref(key);
    const arr = raw ? JSON.parse(raw) : [];
    return Array.isArray(arr) ? arr.filter((e) => Array.isArray(e)) : [];
  } catch {
    return [];
  }
};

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

export const usePromptEditor = ({ source, editorRef, controllerRef, active }: UsePromptEditorParams) => {
  const { state, actions } = source;
  const draftKey = state.draftKey ?? null;
  const historyKey = state.historyKey;
  const suggestEnabled = state.suggest != null;

  const [draft, setDraft] = React.useState<DraftState>(EMPTY_DRAFT);
  const [history, setHistory] = React.useState<ContentPart[][]>(() => loadHistory(historyKey ?? ''));
  const [suggest, setSuggest] = React.useState<SuggestTrigger>(null);
  const [spentSuggestion, setSpentSuggestion] = React.useState('');
  const [preview, setPreview] = React.useState<string | null>(null);

  const historyRef = React.useRef<ContentPart[][]>(history);
  const histIdxRef = React.useRef<number | null>(null);
  const histDraftRef = React.useRef<DraftState>(cloneDraft(EMPTY_DRAFT));
  const lastSentRef = React.useRef<DraftState>(cloneDraft(EMPTY_DRAFT));
  const draftRef = React.useRef<DraftState>(cloneDraft(EMPTY_DRAFT));
  const silentRef = React.useRef(false);
  const undoRef = React.useRef<UndoSnap[]>([]);
  const redoRef = React.useRef<UndoSnap[]>([]);
  const prevSnapRef = React.useRef<UndoSnap>({ text: '', images: [], caret: 0 });
  const lastInputTypeRef = React.useRef('');
  const imgSeqRef = React.useRef(0);
  const hydratedDraftRef = React.useRef<string | null>(null);
  const lastEscAtRef = React.useRef(0);
  const activeRef = React.useRef(active ?? false);
  const suggestRef = React.useRef<AgentSuggestHandle>(null);

  historyRef.current = history;
  draftRef.current = draft;
  activeRef.current = active ?? false;

  const isEmpty = isDraftEmpty(draft);
  const ghostRaw = state.ghost ?? '';
  const ghost = isEmpty && ghostRaw !== spentSuggestion ? ghostRaw : '';
  const argCommands = Object.keys(state.argCommands ?? {});
  const mentionCwd = state.mentionCwd ?? null;
  const mentionEnabled = state.suggest?.file != null;
  const tileId = source.identity.tileId;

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

  const renderAndFocus = (next: DraftState, focus = true) => {
    const el = editorRef.current;
    if (!el) return;
    renderEditor(el, next);
    if (focus) {
      el.focus({ preventScroll: true });
      placeCaretAtEnd(el);
    }
    draftRef.current = next;
  };

  const applyDraft = (next: DraftState) => {
    const el = editorRef.current;
    if (!el) return;
    silentRef.current = true;
    replaceEditor(el, next);
    silentRef.current = false;
    draftRef.current = next;
    prevSnapRef.current = { text: next.text, images: [...next.images], caret: next.text.length };
    lastInputTypeRef.current = '';
  };

  const commitDraft = (next: DraftState) => {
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

  const applySharedText = (text: string) => {
    const el = editorRef.current;
    if (!el) return;
    const { images } = draftRef.current;
    const next = { text: `${text}${images.map((_, i) => `[Image #${i + 1}]`).join('')}`, images: [...images] };
    const caret = document.activeElement === el ? getCaretOffset(el) : null;
    const caretAtEnd = caret !== null && caret >= draftRef.current.text.length;
    renderEditor(el, next);
    if (caretAtEnd) placeCaretAtEnd(el);
    else if (caret !== null) setCaretOffset(el, caret);
    setDraft(next);
    draftRef.current = next;
    prevSnapRef.current = liveSnap();
    lastInputTypeRef.current = '';
    histIdxRef.current = null;
    setSuggest(null);
  };

  const undoFnRef = React.useRef({ undo: doUndo, redo: doRedo });
  undoFnRef.current = { undo: doUndo, redo: doRedo };

  const applyRewoundPrompt = (text: string, images: string[] = []) => {
    const next = withImageMarkers(text, images);
    histIdxRef.current = null;
    setSuggest(null);
    setDraft(next);
    commitDraft(next);
  };

  if (controllerRef) {
    controllerRef.current = {
      focus: (caretEnd: boolean) => {
        const el = editorRef.current;
        if (!el) return;
        el.focus({ preventScroll: true });
        if (caretEnd) placeCaretAtEnd(el);
      },
      setPromptText: applyRewoundPrompt,
      getPrompt: () => cloneDraft(draftRef.current)
    };
  }

  React.useEffect(() => {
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
  }, []);

  React.useEffect(() => {
    if (!draftKey) return;
    if (hydratedDraftRef.current === draftKey) {
      renderAndFocus(draftRef.current, false);
      return;
    }
    hydratedDraftRef.current = draftKey;
    let restored = cloneDraft(EMPTY_DRAFT);
    let editedAt = 0;
    try {
      const raw = getPref(draftKey);
      const parsed = raw ? JSON.parse(raw) : null;
      if (parsed && typeof parsed.text === 'string') {
        restored = { text: parsed.text, images: Array.isArray(parsed.images) ? parsed.images : [] };
        editedAt = typeof parsed.at === 'number' ? parsed.at : 0;
      }
    } catch {
      restored = cloneDraft(EMPTY_DRAFT);
    }
    sharedDraft.seed({ text: removeImageMarkers(restored.text), at: editedAt });
    setDraft(restored);
    setSuggest(null);
    histIdxRef.current = null;
    histDraftRef.current = cloneDraft(EMPTY_DRAFT);
    undoRef.current = [];
    redoRef.current = [];
    prevSnapRef.current = { text: restored.text, images: [...restored.images], caret: restored.text.length };
    lastInputTypeRef.current = '';
    renderAndFocus(restored, activeRef.current && (restored.text.length > 0 || restored.images.length > 0));
  }, [draftKey]);

  // Must stay below the hydration effect: the sync starts from the version that effect seeds.
  const sharedDraft = useSharedDraft(state.draftShared && draftKey ? tileId : null, applySharedText);

  React.useEffect(() => {
    sharedDraft.edit(removeImageMarkers(draftRef.current.text));
  }, [draft]);

  React.useEffect(() => {
    if (!draftKey) return;
    if (isDraftEmpty(draft)) {
      try {
        removePref(draftKey);
      } catch {
        void 0;
      }
      return;
    }
    const t = setTimeout(() => {
      try {
        setPref(draftKey, JSON.stringify({ text: draft.text, images: draft.images, at: sharedDraft.editedAt() }));
      } catch {
        void 0;
      }
    }, 500);
    return () => clearTimeout(t);
  }, [draft, draftKey]);

  const persistHistory = (next: DraftState) => {
    if (!historyKey) return;
    const key = entryKey(next);
    if (!key && next.images.length === 0) return;
    const parts = draftToParts(next);
    const current = loadHistory(historyKey);
    const updated = [...current.filter((e) => entryKey(partsToDraft(e)) !== key), parts].slice(-50);
    try {
      setPref(historyKey, JSON.stringify(updated));
    } catch {
      void 0;
    }
    setHistory(updated);
  };

  const submitDraft = () => {
    const live = draftRef.current;
    if (isDraftEmpty(live)) return;
    const submission = cloneDraft(live);
    persistHistory(submission);
    lastSentRef.current = cloneDraft(submission);
    histIdxRef.current = null;
    histDraftRef.current = cloneDraft(EMPTY_DRAFT);
    setSuggest(null);
    setSpentSuggestion(ghostRaw);
    if (draftKey) {
      try {
        removePref(draftKey);
      } catch {
        void 0;
      }
    }
    setDraft(cloneDraft(EMPTY_DRAFT));
    commitDraft(cloneDraft(EMPTY_DRAFT));
    const result = actions.submit?.(submission.text, submission.images);
    if (result instanceof Promise) {
      result.catch((err) => {
        console.error('[promptbar] send failed', err);
        if (!isDraftEmpty(draftRef.current)) return;
        const restored = cloneDraft(submission);
        setDraft(restored);
        commitDraft(restored);
      });
    }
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
    if (!suggestEnabled) {
      setSuggest(null);
      return;
    }
    const caret = getCaretOffset(el) ?? next.text.length;
    setSuggest(detectSuggestTrigger(next.text, caret, argCommands, mentionEnabled));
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
    const pasted = clipboardImages(e);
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

    const blobs = pasted.length > 0 || fallback ? pasted : await readClipboardImages();
    const paths: string[] = [];
    for (const blob of blobs) {
      try {
        imgSeqRef.current += 1;
        paths.push(await writeTempImage(blob, `${Date.now()}_${imgSeqRef.current}`));
      } catch (err) {
        showToast({ kind: 'error', message: 'Could not attach image', detail: errorText(err) });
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
    if (suggestEnabled) setSuggest(detectSuggestTrigger(cur.text, getCaretOffset(el) ?? cur.text.length, argCommands, mentionEnabled));
    else setSuggest(null);
  };

  const handleDrop = React.useCallback(
    async (paths: string[]) => {
      const el = editorRef.current;
      if (!el || paths.length === 0) return;
      const root = (mentionCwd ?? '').replace(/\\/g, '/').replace(/\/+$/, '');
      const relative = (path: string): string => {
        const normalized = path.replace(/\\/g, '/');
        if (root !== '' && normalized.startsWith(`${root}/`)) return normalized.slice(root.length + 1);
        return normalized;
      };
      const images: string[] = [];
      const mentions: string[] = [];
      for (const path of paths) {
        const mime = IMAGE_MIME[/\.([a-z0-9]+)$/i.exec(path)?.[1]?.toLowerCase() ?? ''];
        if (mime) {
          try {
            const buf = await readFileBytes(path);
            imgSeqRef.current += 1;
            images.push(await writeTempImage(new Blob([buf], { type: mime }), `${Date.now()}_${imgSeqRef.current}`));
          } catch (err) {
            showToast({ kind: 'error', message: 'Could not attach image', detail: errorText(err) });
          }
        } else {
          mentions.push(relative(path));
        }
      }
      if (images.length === 0 && mentions.length === 0) return;
      const cur = draftRef.current;
      const needsSpace = cur.text.length > 0 && !/\s$/.test(cur.text);
      const markers = images.map((_, i) => `[Image #${cur.images.length + i + 1}]`).join('');
      const mentionText = mentions.map((m) => `@${m} `).join('');
      const next = { text: `${cur.text}${needsSpace ? ' ' : ''}${mentionText}${markers}`, images: [...cur.images, ...images] };
      setDraft(next);
      commitDraft(next);
      histIdxRef.current = null;
    },
    [mentionCwd]
  );

  const isDropOverTile = (position: { x: number; y: number }): boolean => {
    const scale = window.devicePixelRatio || 1;
    const hit = document.elementFromPoint(position.x / scale, position.y / scale);
    return hit?.closest('[data-chat-tile]')?.getAttribute('data-chat-tile') === tileId;
  };

  React.useEffect(() => {
    if (mentionCwd === null) return;
    let cancelled = false;
    let unlisten: (() => void) | null = null;
    void getCurrentWebview()
      .onDragDropEvent((e) => {
        if (e.payload.type !== 'drop') return;
        if (!isDropOverTile(e.payload.position)) return;
        void handleDrop(e.payload.paths);
      })
      .then((fn) => {
        if (cancelled) fn();
        else unlisten = fn;
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, [mentionCwd, handleDrop, tileId]);

  const acceptGhost = () => {
    const next = { text: ghostRaw, images: [] };
    setSpentSuggestion(ghostRaw);
    setDraft(next);
    commitDraft(next);
  };

  const onSlashSelect = (item: PromptSuggestion, submit?: boolean) => {
    const name = item.display;
    const inline = state.suggestInline === true;
    const hasArgs = argCommands.includes(name);
    const noSubmit = (name === '/model' && inline) || (name === '/effort' && inline) || hasArgs || item.takesArg === true;
    const doSubmit = submit === true && !noSubmit;
    const next = { text: name + (doSubmit ? '' : ' '), images: [] };
    setDraft(next);
    commitDraft(next);
    if (name === '/model' && inline) setSuggest({ kind: 'model', query: '' });
    else if (name === '/effort' && inline) setSuggest({ kind: 'effort', query: '' });
    else if (hasArgs) setSuggest({ kind: 'arg', query: '', command: name });
    else setSuggest(null);
    if (doSubmit) submitDraft();
  };

  const onFileSelect = (item: PromptSuggestion) => {
    const el = editorRef.current;
    const trigger = suggest;
    if (!el || trigger?.kind !== 'file') return;
    const text = draftRef.current.text;
    const caret = getCaretOffset(el) ?? text.length;
    const tokenStart = caret - trigger.query.length - 1;
    if (tokenStart < 0 || !text.startsWith('@', tokenStart) || text.slice(tokenStart + 1, caret) !== trigger.query) {
      setSuggest(null);
      return;
    }
    const before = text.slice(0, tokenStart);
    const after = text.slice(caret);
    const next = { text: `${before}@${item.display} ${after}`, images: [...draftRef.current.images] };
    setDraft(next);
    commitDraft(next);
    setSuggest(null);
    setCaretOffset(el, before.length + item.display.length + 2);
  };

  const onArgSelect = (item: PromptSuggestion, submit?: boolean) => {
    const command = suggest?.kind === 'arg' ? suggest.command : '';
    const next = { text: `${command} ${item.display}`, images: [] };
    setDraft(next);
    commitDraft(next);
    setSuggest(null);
    if (submit) submitDraft();
  };

  const onEffortSelect = (item: PromptSuggestion, submit?: boolean) => {
    const next = { text: `/effort ${item.display}`, images: [] };
    setDraft(next);
    commitDraft(next);
    setSuggest(null);
    if (submit) submitDraft();
  };

  const onModelSelect = (item: PromptSuggestion, submit?: boolean) => {
    if (submit && actions.modelSubmitOverride) {
      setDraft(cloneDraft(EMPTY_DRAFT));
      commitDraft(cloneDraft(EMPTY_DRAFT));
      setSuggest(null);
      actions.modelSubmitOverride(item.id);
      return;
    }
    const next = { text: `/model ${item.display}`, images: [] };
    setDraft(next);
    commitDraft(next);
    setSuggest(null);
    if (submit) submitDraft();
  };

  const onModelHighlight = (item: PromptSuggestion) => {
    const next = { text: `/model ${item.display}`, images: [] };
    setDraft(next);
    applyDraft(next);
  };

  const handleEscape = () => {
    const now = Date.now();
    const doubleEsc = now - lastEscAtRef.current < DOUBLE_ESC_MS;
    lastEscAtRef.current = doubleEsc ? 0 : now;
    if (doubleEsc && actions.rewind?.()) return;
    if (actions.escape?.() !== true) return;
    if (state.restoreOnEscape && isDraftEmpty(draftRef.current) && !isDraftEmpty(lastSentRef.current)) {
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
      if (!actions.sigint) return;
      e.preventDefault();
      e.stopPropagation();
      actions.sigint();
      return;
    }
    if (e.key === 'Tab' && e.shiftKey) {
      if (!actions.cyclePermission) return;
      e.preventDefault();
      e.stopPropagation();
      actions.cyclePermission();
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
      if (!actions.focusOutside) return;
      e.preventDefault();
      e.stopPropagation();
      actions.focusOutside();
      return;
    }
    if (e.key === 'Escape') {
      if (!actions.escape && !actions.rewind) return;
      e.preventDefault();
      e.stopPropagation();
      handleEscape();
      return;
    }
    if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing && e.nativeEvent.keyCode !== 229) {
      if (!actions.submit) return;
      e.preventDefault();
      submitDraft();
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

  const closePreview = () => setPreview(null);
  const closeSuggest = () => setSuggest(null);

  return {
    isEmpty,
    ghost,
    suggest,
    suggestRef,
    preview,
    closePreview,
    closeSuggest,
    handleInput,
    handleEditorClick,
    handlePaste,
    onKeyDown,
    onSlashSelect,
    onFileSelect,
    onArgSelect,
    onEffortSelect,
    onModelSelect,
    onModelHighlight
  };
};