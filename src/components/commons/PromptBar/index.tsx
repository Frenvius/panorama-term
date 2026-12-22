import type { PromptBarSource } from '~/domain/interfaces/promptBar.interface';
import type { PromptEditorController } from '~/usecase/hooks/usePromptEditor';

import React from 'react';
import { Brain, Sparkles, ChevronDown } from 'lucide-react';

import Shells from '~/components/Terminal/AgentBar/Shells';
import Subagents from '~/components/Terminal/AgentBar/Subagents';
import ClaudeLogo from '~/components/commons/ClaudeLogo';
import ImageViewer from '~/components/commons/ImageViewer';
import { coverLayout } from '~/components/Terminal/AgentBar/cover';
import { EFFORT_LEVELS } from '~/components/Terminal/AgentBar/constants';
import { modeKey } from '~/components/Terminal/AgentBar/parse';
import { usePromptEditor } from '~/usecase/hooks/usePromptEditor';
import { useTempImageUrl } from '~/usecase/hooks/useTempImageUrl';
import { KimiLogo, PiLogo, CodexLogo, OpenCodeLogo, AntigravityLogo, GenericAgentLogo } from '~/components/commons/AgentIcons';
import { contextLevel } from '~/usecase/util/contextLevel';
import { placeCaretAtEnd } from './editor';
import { LEVEL_COLOR } from './constants';

import ModelMenu from './ModelMenu';
import ModelPicker from './ModelPicker';
import Suggest from './Suggest';
import ContextPanel from './ContextPanel';

import styles from './styles.module.scss';

interface PromptBarProps {
  source: PromptBarSource;
  controllerRef?: React.RefObject<PromptEditorController | null>;
  actionsInline?: React.ReactNode;
  actionsExtra?: React.ReactNode;
  footerExtra?: React.ReactNode;
  inline?: boolean;
  active?: boolean;
}

const MODE_CLASS: Record<string, string> = {
  plan: styles.modePlan,
  auto: styles.modeAuto,
  bypass: styles.modeBypass,
  accept: styles.modeAccept,
  default: ''
};

const formatCost = (v: number): string => {
  if (v > 0 && v < 0.01) return '<$0.01';
  if (v >= 1000) return `$${(v / 1000).toFixed(1)}k`;
  return `$${v.toFixed(2)}`;
};

const PromptBar = ({ source, controllerRef, actionsInline, actionsExtra, footerExtra, inline, active }: PromptBarProps) => {
  const { state, actions, identity } = source;

  const editorRef = React.useRef<HTMLDivElement>(null);
  const editor = usePromptEditor({ source, editorRef, controllerRef, active });
  const previewSrc = useTempImageUrl(editor.preview);

  const [modelMenu, setModelMenu] = React.useState(false);
  const [effortMenu, setEffortMenu] = React.useState(false);
  const [permissionMenu, setPermissionMenu] = React.useState(false);
  const [accountMenu, setAccountMenu] = React.useState(false);
  const [shellsOpen, setShellsOpen] = React.useState(false);
  const [contextOpen, setContextOpen] = React.useState(false);
  const [coverSize, setCoverSize] = React.useState({ tile: 0, natural: 0 });

  const barRef = React.useRef<HTMLDivElement>(null);
  const contentRef = React.useRef<HTMLDivElement>(null);
  const modelRef = React.useRef<HTMLDivElement>(null);
  const effortRef = React.useRef<HTMLDivElement>(null);
  const permissionRef = React.useRef<HTMLDivElement>(null);
  const accountRef = React.useRef<HTMLDivElement>(null);
  const contextRef = React.useRef<HTMLDivElement>(null);

  const shells = state.shells ?? [];
  const tasksTile = state.taskCount != null;
  const taskCount = state.taskCount ?? shells.length;
  const taskNoun = tasksTile ? 'task' : 'shell';
  const subagents = state.subagents ?? [];
  const viewing = state.viewingSubagent ?? '';
  const kind = identity.kind;
  const overlayActive = state.overlay != null && !state.hidden;
  const cover = coverLayout(coverSize.tile, coverSize.natural, state.overlay?.gridRows ?? 0, state.overlay?.inputTop ?? null);
  const shiftPx = overlayActive ? cover.shiftPx : 0;
  const effortColor = EFFORT_LEVELS.find((l) => l.id === state.currentEffort)?.color;
  const permissionLabel = state.permissionOptions?.find((o) => o.value === state.currentPermission)?.label ?? state.currentPermission ?? '';
  const accountLabel = state.accounts?.find((a) => a.id === state.currentAccount)?.label ?? '';
  const hasStatus = Boolean(
    state.statusModel
      || state.statusMode
      || state.statusFocus
      || state.progress != null
      || state.currentEffort
      || state.costUsd != null
      || taskCount > 0
      || state.permissionOptions
      || (state.accounts?.length ?? 0) > 1
      || (footerExtra != null && state.extrasVisible === true)
  );

  const meterFill = state.progress != null
    ? { width: `${Math.min(100, Math.max(0, state.progress))}%`, background: LEVEL_COLOR[contextLevel(state.progress, state.contextTokens)] }
    : undefined;

  const sending = state.sendingCount ?? 0;
  const hintLine =
    sending > 0
      ? sending > 1
        ? `Sending prompt... ${sending - 1} queued`
        : 'Sending prompt...'
      : editor.suggest
        ? 'Enter select & send - Tab complete - Esc close'
        : editor.ghost
          ? 'Tab accept suggestion - Enter send - Shift+Enter newline'
          : state.hint ?? 'Enter send - Shift+Enter newline';

  const barStyle = state.hidden ? { display: 'none' } : state.overlay ? { minHeight: cover.minHeightPx ?? undefined } : undefined;

  const logo =
    kind === 'codex' ? <CodexLogo size={18} />
    : kind === 'antigravity' ? <AntigravityLogo size={18} />
    : kind === 'pi' ? <PiLogo size={18} />
    : kind === 'kimi' ? <KimiLogo size={18} />
    : kind === 'opencode' ? <OpenCodeLogo size={18} />
    : kind === 'generic' ? <GenericAgentLogo size={18} />
    : <ClaudeLogo />;

  const hideToggleRef = React.useRef(actions.hideToggle);
  hideToggleRef.current = actions.hideToggle;
  const shiftPxRef = React.useRef(actions.onShiftPx);
  shiftPxRef.current = actions.onShiftPx;

  React.useEffect(() => {
    if (!modelMenu && !effortMenu && !permissionMenu && !accountMenu && !contextOpen) return;
    const onDown = (e: MouseEvent) => {
      if (!modelRef.current?.contains(e.target as Node)) setModelMenu(false);
      if (!effortRef.current?.contains(e.target as Node)) setEffortMenu(false);
      if (!permissionRef.current?.contains(e.target as Node)) setPermissionMenu(false);
      if (!accountRef.current?.contains(e.target as Node)) setAccountMenu(false);
      if (!contextRef.current?.contains(e.target as Node)) setContextOpen(false);
    };
    window.addEventListener('mousedown', onDown, true);
    return () => window.removeEventListener('mousedown', onDown, true);
  }, [modelMenu, effortMenu, permissionMenu, accountMenu, contextOpen]);

  React.useEffect(() => {
    if (!state.hideActive) return;
    const onKey = (e: KeyboardEvent) => {
      if (!e.ctrlKey || e.shiftKey || e.metaKey || e.altKey) return;
      if (e.key !== 'g' && e.key !== 'G') return;
      e.preventDefault();
      e.stopPropagation();
      hideToggleRef.current?.();
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [state.hideActive]);

  React.useEffect(() => {
    if (!state.tabToBar) return;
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
  }, [state.tabToBar]);

  React.useEffect(() => {
    if (!shells.length) setShellsOpen(false);
  }, [shells.length]);

  React.useLayoutEffect(() => {
    const bar = barRef.current;
    const content = contentRef.current;
    const tile = bar?.parentElement;
    if (!overlayActive || !bar || !content || !tile) return;
    // Layout sizes (offsetHeight), not getBoundingClientRect: tiles are scaled by the canvas zoom,
    // while the terminal rows (TERM_ROW_PX) are counted in unscaled pixels.
    const measure = () => {
      const style = getComputedStyle(bar);
      const parts = Array.from(content.children) as HTMLElement[];
      const gaps = Math.max(0, parts.length - 1) * parseFloat(getComputedStyle(content).rowGap || '0');
      const stacked = parts.reduce((sum, part) => sum + part.offsetHeight, gaps);
      const natural = stacked + parseFloat(style.paddingTop) + parseFloat(style.paddingBottom) + parseFloat(style.borderTopWidth) + parseFloat(style.borderBottomWidth);
      const height = tile.offsetHeight;
      setCoverSize((prev) => (prev.tile === height && prev.natural === natural ? prev : { tile: height, natural }));
    };
    const observer = new ResizeObserver(measure);
    observer.observe(content);
    Array.from(content.children).forEach((part) => observer.observe(part));
    observer.observe(tile);
    measure();
    return () => observer.disconnect();
  }, [overlayActive]);

  React.useLayoutEffect(() => {
    shiftPxRef.current?.(shiftPx);
  }, [shiftPx]);

  React.useEffect(() => () => shiftPxRef.current?.(0), []);

  const toggleModelMenu = () => setModelMenu((o) => !o);
  const toggleEffortMenu = () => setEffortMenu((o) => !o);
  const togglePermissionMenu = () => setPermissionMenu((o) => !o);
  const toggleAccountMenu = () => setAccountMenu((o) => !o);
  const toggleShells = () => {
    if (!tasksTile || !actions.openTasks?.()) setShellsOpen((o) => !o);
  };
  const toggleContext = () => setContextOpen((o) => !o);
  const compactContext = () => {
    setContextOpen(false);
    actions.compact?.();
  };
  const restore = () => actions.restore?.();

  const pickModel = (id: string) => {
    actions.setModel?.(id);
    setModelMenu(false);
  };

  const toggleFast = () => {
    actions.setFast?.();
    setModelMenu(false);
  };

  const pickEffort = (id: string) => {
    actions.setEffort?.(id);
    setEffortMenu(false);
  };

  const pickPermission = (mode: string) => {
    actions.setPermissionMode?.(mode);
    setPermissionMenu(false);
  };

  const pickAccount = (id: string) => {
    actions.setAccount?.(id);
    setAccountMenu(false);
  };

  const focusEditor = (e: React.MouseEvent<HTMLDivElement>) => {
    const target = e.target as HTMLElement;
    if (target.closest('[data-imgpath]') || target.closest('[data-shells]') || target.closest('[data-orch-chip]') || target.closest(`.${styles.actions}`) || target.closest(`.${styles.editor}`)) return;
    const el = editorRef.current;
    if (el) {
      el.focus({ preventScroll: true });
      placeCaretAtEnd(el);
    }
  };

  const suggestSelect = {
    arg: editor.onArgSelect,
    slash: editor.onSlashSelect,
    model: editor.onModelSelect,
    effort: editor.onEffortSelect,
    file: editor.onFileSelect
  };

  const suggestFetch = editor.suggest
    ? editor.suggest.kind === 'arg'
      ? (query: string) => state.suggest?.arg?.(query, editor.suggest?.kind === 'arg' ? editor.suggest.command : '') ?? []
      : state.suggest?.[editor.suggest.kind] ?? (() => [])
    : undefined;

  const showActions = (state.effortOptions?.length ?? 0) > 0 || Boolean(state.modelCatalog) || Boolean(state.modelPicker) || actionsInline != null;

  return (
    <>
      {state.restoreAvailable && (
        <button className={styles.restore} title="Restore prompt (Ctrl+G)" onClick={restore}>
          {logo}
        </button>
      )}
      <div
        ref={barRef}
        className={inline ? `${styles.bar} ${styles.inline}` : styles.bar}
        data-agent={kind}
        style={barStyle}
        onClick={focusEditor}
        data-chat-composer
      >
        <div ref={contentRef} className={styles.content}>
          <div className={styles.row}>
            <div className={styles.logo} aria-hidden="true">
              {logo}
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
              data-placeholder={editor.ghost || state.placeholder}
              data-empty={editor.isEmpty ? 'true' : undefined}
              onInput={editor.handleInput}
              onPaste={editor.handlePaste}
              onClick={editor.handleEditorClick}
              onKeyDown={editor.onKeyDown}
            />
            {showActions && (
              <div className={styles.actions}>
                {(state.effortOptions?.length ?? 0) > 0 && actions.setEffort && (
                  <div className={styles.action} ref={effortRef}>
                    <button
                      type="button"
                      title={state.currentEffort ? `Effort: ${state.currentEffort}` : 'Set effort'}
                      className={styles.effort}
                      style={effortColor ? { color: effortColor } : undefined}
                      onClick={toggleEffortMenu}
                    >
                      <Brain size={14} />
                    </button>
                    {effortMenu && (
                      <div className={styles.menu}>
                        {state.effortOptions?.map((l) => (
                          <button
                            key={l.id}
                            type="button"
                            style={{ color: l.color }}
                            onClick={() => pickEffort(l.id)}
                            className={l.id === state.currentEffort ? `${styles.menuItem} ${styles.menuActive}` : styles.menuItem}
                          >
                            {l.label}
                            {l.description && <span className={styles.menuSub}>{l.description}</span>}
                          </button>
                        ))}
                      </div>
                    )}
                  </div>
                )}
                {(state.modelCatalog || state.modelPicker) && (
                  <div className={styles.action} ref={modelRef}>
                    <button type="button" className={styles.model} title="Switch model" onClick={toggleModelMenu}>
                      {state.modelButtonLabel ?? 'Model'}
                      <ChevronDown size={11} />
                    </button>
                    {modelMenu && state.modelPicker && <ModelPicker picker={state.modelPicker} onClose={() => setModelMenu(false)} />}
                    {modelMenu && !state.modelPicker && state.modelCatalog && (
                      <ModelMenu catalog={state.modelCatalog} current={state.currentModelId ?? ''} onFast={toggleFast} onPick={pickModel} />
                    )}
                  </div>
                )}
                {actionsInline}
              </div>
            )}
            {actionsExtra}
          </div>
          <div className={styles.bottom}>
            <div className={styles.hints}>
              {hintLine}
            </div>
            {(subagents.length > 0 || viewing !== '') && (actions.viewSubagent || viewing === '') && (
              <Subagents agents={subagents} viewing={viewing} onView={actions.viewSubagent} />
            )}
            {shells.length > 0 && <Shells open={shellsOpen} shells={shells} />}
            {hasStatus && (
              <div className={styles.footer}>
                {state.permissionOptions && actions.setPermissionMode ? (
                  <div className={styles.chipWrap} ref={permissionRef}>
                    <button
                      type="button"
                      className={`${styles.chip} ${styles.chipMode} ${MODE_CLASS[modeKey(state.currentPermission ?? permissionLabel)]}`}
                      onClick={togglePermissionMenu}
                      aria-label="Permission mode"
                    >
                      <Sparkles size={10} />
                      <span className={styles.chipLabel}>{permissionLabel}</span>
                    </button>
                    {permissionMenu && (
                      <div className={`${styles.menu} ${styles.menuStart}`}>
                        {state.permissionOptions.map((o) => (
                          <button
                            key={o.value}
                            type="button"
                            className={o.value === state.currentPermission ? `${styles.menuItem} ${styles.menuActive}` : styles.menuItem}
                            onClick={() => pickPermission(o.value)}
                          >
                            {o.label}
                          </button>
                        ))}
                      </div>
                    )}
                  </div>
                ) : state.statusMode ? (
                  <span className={`${styles.chip} ${styles.chipMode} ${MODE_CLASS[modeKey(state.statusMode)]}`}>
                    <Sparkles size={10} />
                    <span className={styles.chipLabel}>{state.statusMode}</span>
                  </span>
                ) : null}
                {state.statusModel && (
                  <span className={styles.chip}>
                    <span className={styles.chipLabel}>{state.statusModel.label}</span>
                    {state.statusModel.context && <span className={styles.chipSub}>{state.statusModel.context}</span>}
                  </span>
                )}
                {state.currentEffort && (
                  <span className={styles.chip} style={effortColor ? { color: effortColor } : undefined}>
                    <Brain size={9} />
                    <span className={styles.chipLabel}>{state.currentEffort}</span>
                  </span>
                )}
                {state.statusFocus && (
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
                    <span>{taskCount === 1 ? `1 ${taskNoun}` : `${taskCount} ${taskNoun}s`}</span>
                  </button>
                )}
                {footerExtra}
                {(state.accounts?.length ?? 0) > 1 && actions.setAccount && (
                  <div className={styles.chipWrap} ref={accountRef}>
                    <button type="button" className={styles.chip} onClick={toggleAccountMenu} aria-label="Account">
                      <span className={styles.chipLabelRaw}>{accountLabel || 'Account'}</span>
                    </button>
                    {accountMenu && (
                      <div className={styles.menu}>
                        {state.accounts?.map((a) => (
                          <button
                            key={a.id}
                            type="button"
                            className={a.id === state.currentAccount ? `${styles.menuItem} ${styles.menuActive}` : styles.menuItem}
                            onClick={() => pickAccount(a.id)}
                          >
                            {a.label}
                          </button>
                        ))}
                      </div>
                    )}
                  </div>
                )}
                {(state.progress != null || state.costUsd != null) && (
                  <span className={styles.meter}>
                    {state.costUsd != null && (
                      <span className={`${styles.chip} ${styles.cost}`}>
                        <span className={styles.chipLabel}>{formatCost(state.costUsd)}</span>
                      </span>
                    )}
                    {state.progress != null && !state.contextDetail && (
                      <>
                        <span className={styles.track}>
                          <span className={styles.fill} style={meterFill} />
                        </span>
                        <span className={styles.progressLabel}>{state.progress}%</span>
                      </>
                    )}
                    {state.progress != null && state.contextDetail && (
                      <div className={styles.chipWrap} ref={contextRef}>
                        <button
                          type="button"
                          aria-expanded={contextOpen}
                          aria-label="Context details"
                          className={styles.meterButton}
                          onClick={toggleContext}
                        >
                          <span className={styles.track}>
                            <span className={styles.fill} style={meterFill} />
                          </span>
                          <span className={styles.progressLabel}>{state.progress}%</span>
                        </button>
                        {contextOpen && (
                          <ContextPanel
                            progress={state.progress}
                            costUsd={state.costUsd ?? null}
                            detail={state.contextDetail}
                            onCompact={actions.compact ? compactContext : undefined}
                          />
                        )}
                      </div>
                    )}
                  </span>
                )}
              </div>
            )}
          </div>
        </div>
        {editor.suggest && suggestFetch && (
          <Suggest
            ref={editor.suggestRef}
            query={editor.suggest.query}
            fetchFn={suggestFetch}
            onSelect={suggestSelect[editor.suggest.kind]}
            onHighlight={editor.suggest.kind === 'model' ? editor.onModelHighlight : undefined}
            onClose={editor.closeSuggest}
          />
        )}
      </div>
      {previewSrc && <ImageViewer src={previewSrc} onClose={editor.closePreview} />}
    </>
  );
};

export default PromptBar;