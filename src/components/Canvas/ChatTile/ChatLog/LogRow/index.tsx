import type { ChatPermissionMode } from '~/domain/interfaces/chatSession.interface';
import type { ChatPermissionWireDecision } from '../../types';
import type { ChatAppearance } from '~/usecase/util/chatAppearance';
import type { ChatLogRow } from '~/usecase/converter/chatSession.converter';
import type { MarkdownSlots } from '~/usecase/util/markdownRender';
import type { ContextMenuEntry } from '~/components/commons/ContextMenu';

import React from 'react';
import { Copy, Undo2, ChevronRight } from 'lucide-react';

import UserText from '../UserText';
import UserImage from '../UserImage';
import ChatImage from '../ChatImage';
import SentFiles from '../SentFiles';
import LocalLink from '../LocalLink';
import LocalImage from '../LocalImage';
import { resolveLocalTarget } from '~/usecase/util/localFileRefs';
import { SEND_FILE_TOOL } from '~/usecase/util/sentFiles';
import InlineDiff from '../InlineDiff';
import styles from './styles.module.scss';
import { rowMenuItems } from '../rowMenuItems';
import { highlightNodes, highlightText } from '../highlight';
import { langOf } from '~/usecase/util/diff';
import { openUrl } from '~/adapter/shell/shell.client';
import CodeBlock from '~/components/MarkdownView/CodeBlock';
import QuestionBlock from '../QuestionBlock';
import MessageActions from '../MessageActions';
import Collapse from '~/components/commons/Collapse';
import ContextMenu from '~/components/commons/ContextMenu';
import { renderMarkdown } from '~/usecase/util/markdownRender';
import { splitMarkdownBlocks } from '~/usecase/util/markdownBlocks';
import { errorHint, toolMainArg, stoppedLabel, toolResultSummary } from '~/usecase/util/chatFormat';
import { computeEditDiff, computeWriteDiff } from '~/usecase/util/chatDiff';
import {
  DECISION_LABEL,
  TODO_GLYPHS,
  fileEditDiffs,
  formatTokens,
  interruptedFooterLabel,
  turnFooterLabel,
  turnFooterTooltip
} from '../../constants';

interface LogRowProps {
  row: ChatLogRow;
  cwd: string;
  appearance: ChatAppearance;
  sentAt: number | null;
  selected: boolean;
  expanded: boolean;
  actionsBelow: boolean;
  findQuery?: string;
  findActive?: boolean;
  questionAnswer: Record<string, string[]> | undefined;
  onSelect: (id: string) => void;
  onToggleExpand: (id: string) => void;
  onCopy: (row: ChatLogRow) => void;
  onRewind?: (id: string) => void;
  onResolve: (decision: ChatPermissionWireDecision, mode?: ChatPermissionMode, message?: string) => void;
  onAnswer: (requestId: string, answers: Record<string, string[]>) => void;
}

interface RowMenu {
  x: number;
  y: number;
  items: ContextMenuEntry[];
}

const followLink = (e: React.MouseEvent<HTMLAnchorElement>) => {
  e.preventDefault();
  openUrl(e.currentTarget.getAttribute('href') ?? '');
};

const createSlots = (cwd: string): MarkdownSlots => ({
  code: (lang, text, key) => <CodeBlock key={key} lang={lang} code={text} />,
  image: (src, alt, key) => {
    const local = resolveLocalTarget(src, cwd, true);
    if (local) return <LocalImage key={key} path={local.path} alt={alt} />;
    return <ChatImage key={key} src={src} alt={alt} sizeKey={src} className={styles.mdImage} />;
  },
  link: (href, children, key) => {
    const local = resolveLocalTarget(href, cwd, false);
    if (local) {
      return (
        <LocalLink key={key} path={local.path}>
          {children}
        </LocalLink>
      );
    }
    return (
      <a key={key} href={href} title={href} onClick={followLink}>
        {children}
      </a>
    );
  }
});

interface MarkdownBlockProps {
  text: string;
  cwd: string;
  query?: string;
  active?: boolean;
}

interface MarkdownTextProps {
  text: string;
  cwd: string;
  query?: string;
  active?: boolean;
}

const MarkdownBlock = React.memo(({ text, cwd, query, active }: MarkdownBlockProps) => {
  const nodes = React.useMemo(
    () => highlightNodes(renderMarkdown(text, createSlots(cwd)), query, active),
    [text, cwd, query, active]
  );
  return <>{nodes}</>;
});

const MarkdownText = ({ text, cwd, query, active }: MarkdownTextProps) => {
  const blocks = React.useMemo(() => splitMarkdownBlocks(text), [text]);
  return (
    <div className={styles.markdown}>
      {blocks.map((block, index) => (
        <MarkdownBlock key={index} text={block} cwd={cwd} query={query} active={active} />
      ))}
    </div>
  );
};

const LogRow = ({ row, cwd, appearance, sentAt, selected, expanded, actionsBelow, findQuery, findActive, questionAnswer, onSelect, onToggleExpand, onCopy, onRewind, onResolve, onAnswer }: LogRowProps) => {
  const [showAll, setShowAll] = React.useState(false);
  const [diffHidden, setDiffHidden] = React.useState(false);
  const [feedbackOpen, setFeedbackOpen] = React.useState(false);
  const [feedbackText, setFeedbackText] = React.useState('');
  const [menu, setMenu] = React.useState<RowMenu | null>(null);

  const copyClick = (e: React.MouseEvent) => {
    e.stopPropagation();
    onCopy(row);
  };

  const rewindClick = (e: React.MouseEvent) => {
    e.stopPropagation();
    onRewind?.(row.id);
  };

  const openMenu = (e: React.MouseEvent<HTMLDivElement>) => {
    const target = e.target as Element;
    e.stopPropagation();
    if (!e.currentTarget.contains(target)) return;
    e.preventDefault();
    const items = rowMenuItems({
      target,
      row: e.currentTarget,
      onCopy: () => onCopy(row),
      onRewind: row.kind === 'user' && onRewind ? () => onRewind(row.id) : undefined
    });
    setMenu({ x: e.clientX, y: e.clientY, items });
  };
  const closeMenu = React.useCallback(() => setMenu(null), []);

  const selectClick = () => onSelect(row.id);

  const toggleExpandClick = (e: React.MouseEvent) => {
    e.stopPropagation();
    onSelect(row.id);
    onToggleExpand(row.id);
  };

  const resolveAllow = (e: React.MouseEvent) => {
    e.stopPropagation();
    onResolve('allow');
  };

  const resolveAllowSession = (e: React.MouseEvent) => {
    e.stopPropagation();
    onResolve('allowForSession');
  };

  const resolveDeny = (e: React.MouseEvent) => {
    e.stopPropagation();
    onResolve('deny');
  };

  const approveEdits = (e: React.MouseEvent) => {
    e.stopPropagation();
    onResolve('allow', 'accept_edits');
  };

  const approveAsk = (e: React.MouseEvent) => {
    e.stopPropagation();
    onResolve('allow', 'ask');
  };

  const toggleFeedback = (e: React.MouseEvent) => {
    e.stopPropagation();
    setFeedbackOpen((open) => !open);
  };

  const submitFeedback = (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (e.key !== 'Enter') return;
    e.preventDefault();
    onResolve('deny', undefined, feedbackText.trim());
  };

  const toggleDiffClick = (e: React.MouseEvent) => {
    e.stopPropagation();
    onSelect(row.id);
    setDiffHidden((hidden) => !hidden);
  };

  const showMoreClick = (e: React.MouseEvent) => {
    e.stopPropagation();
    setShowAll(true);
  };

  const showLessClick = (e: React.MouseEvent) => {
    e.stopPropagation();
    setShowAll(false);
  };

  let content: React.ReactNode = null;
  let shellClass = styles.row;
  const hasFooter = appearance === 'chat' && (row.kind === 'user' || row.kind === 'assistant');

  if (row.kind === 'user' && appearance === 'chat') {
    shellClass = `${styles.row} ${styles.bubbleRow}`;
    content = (
      <>
        <div className={styles.bubbleStack}>
          {row.images.length > 0 && (
            <div className={styles.bubbleImages}>
              {row.images.map((path) => (
                <UserImage key={path} path={path} />
              ))}
            </div>
          )}
          <div className={styles.bubble}>
            <div className={styles.bubbleText}>
              <UserText text={row.text} query={findQuery} active={findActive} images={row.images} />
            </div>
          </div>
        </div>
        <MessageActions sentAt={sentAt} onCopy={copyClick} className={styles.messageActions} onRewind={onRewind && rewindClick} />
      </>
    );
  } else if (row.kind === 'assistant' && appearance === 'chat') {
    shellClass = `${styles.row} ${styles.answerRow}`;
    content = (
      <>
        <div className={styles.answer}>
          <MarkdownText text={row.text} cwd={cwd} query={findQuery} active={findActive} />
        </div>
        {!actionsBelow && <MessageActions sentAt={sentAt} onCopy={copyClick} className={`${styles.messageActions} ${styles.answerActions}`} />}
      </>
    );
  } else if (row.kind === 'user') {
    shellClass = `${styles.row} ${styles.userRow}`;
    content = (
      <div className={styles.userBody}>
        <span className={styles.userPrompt}>❯</span>
        <div className={styles.userContent}>
          <div className={styles.userText}>
            <UserText text={row.text} query={findQuery} active={findActive} images={row.images} />
            {onRewind && (
              <button type="button" className={styles.rewindBtn} onClick={rewindClick} aria-label="Rewind to this message" title="Rewind to this message">
                <Undo2 size={12} strokeWidth={2} />
              </button>
            )}
          </div>
          {row.images.length > 0 && (
            <div className={styles.userImages}>
              {row.images.map((path) => (
                <UserImage key={path} path={path} />
              ))}
            </div>
          )}
        </div>
      </div>
    );
  } else if (row.kind === 'assistant') {
    content = (
      <div className={`${styles.gutterRow} ${styles.messageBody}`}>
        <span className={styles.bulletAssistant}>●</span>
        <div className={styles.gutterContent}>
          <MarkdownText text={row.text} cwd={cwd} query={findQuery} active={findActive} />
        </div>
      </div>
    );
  } else if (row.kind === 'reasoning') {
    const hasText = row.text !== null && row.text.trim().length > 0;
    const label = row.tokens !== null ? `Thinking (${formatTokens(row.tokens)} tokens)` : 'Thinking';
    content = (
      <div className={styles.gutterRow}>
        <span className={styles.bulletDim}>∴</span>
        <div className={styles.gutterContent}>
          {hasText ? (
            <button type="button" className={styles.thinkingToggle} onClick={toggleExpandClick}>
              <span className={styles.thinkingLabel}>{label}</span>
            </button>
          ) : (
            <span className={styles.thinkingLabel}>{label}</span>
          )}
          {hasText && (
            <Collapse open={expanded}>
              <div className={styles.thinkingBody}>{row.text}</div>
            </Collapse>
          )}
        </div>
      </div>
    );
  } else if (row.kind === 'tool' && row.title === SEND_FILE_TOOL) {
    content = (
      <div className={styles.gutterRow}>
        <span className={styles.bulletAssistant}>●</span>
        <div className={styles.gutterContent}>
          <SentFiles input={row.input} cwd={cwd} />
        </div>
      </div>
    );
  } else if (row.kind === 'tool') {
    const isRunning = row.status === 'running';
    const isError = row.status === 'error';
    const bulletClass = isRunning ? styles.bulletRunning : isError ? styles.bulletError : styles.bulletOk;
    const mainArg = toolMainArg(row.input, row.toolKind, cwd);
    const summary = row.status !== 'running' ? toolResultSummary(row.title, row.toolKind, row.input, row.output, isError) : '';
    const inp = (row.input && typeof row.input === 'object' ? row.input : {}) as Record<string, unknown>;
    const isEditTool = row.title === 'Edit' || (row.toolKind === 'file_edit' && 'old_string' in inp);
    const isWriteTool = row.title === 'Write' || (row.toolKind === 'file_edit' && 'content' in inp && !('old_string' in inp));
    const isMultiEdit = row.toolKind === 'file_edit' && Array.isArray((inp as { changes?: unknown }).changes);
    const legacyDiffs = isMultiEdit ? fileEditDiffs(row.input) : [];
    let editDiff: ReturnType<typeof computeEditDiff> | null = null;
    let writeDiff: ReturnType<typeof computeWriteDiff> | null = null;
    if (isEditTool && row.status !== 'running') {
      editDiff = computeEditDiff(
        typeof inp.old_string === 'string' ? inp.old_string : '',
        typeof inp.new_string === 'string' ? inp.new_string : ''
      );
    }
    if (isWriteTool && row.status !== 'running') {
      writeDiff = computeWriteDiff(typeof inp.content === 'string' ? inp.content : '');
    }
    const hasInlineDiff = editDiff !== null || writeDiff !== null || legacyDiffs.length > 0;
    const filePath = typeof inp.file_path === 'string' ? inp.file_path : typeof inp.path === 'string' ? inp.path : '';
    const lang = langOf(filePath);
    const collapsible = hasInlineDiff || (!isRunning && row.output.length > 0);
    const open = hasInlineDiff ? !diffHidden : expanded;
    const outputLines = row.output.split('\n');
    const hiddenLines = showAll ? 0 : Math.max(0, outputLines.length - 12);
    const visibleOutput = showAll ? outputLines : outputLines.slice(0, 12);
    content = (
      <div className={styles.gutterRow}>
        <button type="button" className={bulletClass} onClick={toggleExpandClick} title={row.status}>
          ●
        </button>
        <div className={styles.gutterContent}>
          {collapsible ? (
            <button
              type="button"
              aria-expanded={open}
              className={`${styles.toolHeader} ${styles.toolHeaderButton}`}
              onClick={hasInlineDiff ? toggleDiffClick : toggleExpandClick}
            >
              <span className={styles.toolName}>{highlightText(row.title, findQuery, findActive)}</span>
              {mainArg && <span className={styles.toolArg}>({highlightText(mainArg, findQuery, findActive)})</span>}
              <ChevronRight size={12} className={open ? `${styles.toolChevron} ${styles.toolChevronOpen}` : styles.toolChevron} />
            </button>
          ) : (
            <div className={styles.toolHeader}>
              <span className={styles.toolName}>{highlightText(row.title, findQuery, findActive)}</span>
              {mainArg && <span className={styles.toolArg}>({highlightText(mainArg, findQuery, findActive)})</span>}
            </div>
          )}
          {summary && (
            <div className={isError ? styles.toolSummaryError : styles.toolSummary}>
              <span className={styles.summaryTree}>{'└ '}</span>
              {highlightText(summary, findQuery, findActive)}
            </div>
          )}
          {hasInlineDiff && (
            <Collapse open={!diffHidden}>
              <div className={styles.toolDiffBlock}>
                {editDiff && <InlineDiff lang={lang} lines={editDiff.lines} overflow={editDiff.overflow} />}
                {writeDiff && <InlineDiff lang={lang} lines={writeDiff.lines} overflow={writeDiff.overflow} />}
                {legacyDiffs.map((entry, i) => (
                  <div key={i} className={styles.legacyDiff}>
                    {entry.path && <div className={styles.diffPath}>{entry.path}</div>}
                    {entry.diff.split('\n').map((line, j) => (
                      <div
                        key={j}
                        className={
                          line.startsWith('+') && !line.startsWith('+++')
                            ? styles.diffAdd
                            : line.startsWith('-') && !line.startsWith('---')
                              ? styles.diffDel
                              : styles.diffCtx
                        }
                      >
                        <span className={styles.diffMarker}>{line[0] ?? ' '}</span>
                        <span className={styles.diffText}>{line.slice(1)}</span>
                      </div>
                    ))}
                  </div>
                ))}
              </div>
            </Collapse>
          )}
          {!hasInlineDiff && row.output && (
            <Collapse open={expanded}>
              <div className={styles.toolOutputBlock}>
                <pre className={isError ? styles.toolOutputError : styles.toolOutput}>{visibleOutput.join('\n')}</pre>
                {(hiddenLines > 0 || showAll) && (
                  <button type="button" className={styles.toolToggle} onClick={showAll ? showLessClick : showMoreClick}>
                    {showAll ? 'show less' : `show more (${hiddenLines} more lines)`}
                  </button>
                )}
              </div>
            </Collapse>
          )}
        </div>
      </div>
    );
  } else if (row.kind === 'permission') {
    const pending = row.decision === null;
    const isPlanPermission = row.title === 'ExitPlanMode';
    shellClass = pending ? `${styles.row} ${styles.permissionPending}` : `${styles.row} ${styles.permissionResolved}`;
    content = (
      <div className={styles.permission}>
        <div className={styles.permissionHeader}>
          <span className={pending ? styles.permissionGlyphPending : styles.permissionGlyph}>●</span>
          <span className={styles.permissionTitle}>{row.title}</span>
        </div>
        {row.detail && <div className={styles.permissionDetail}>{row.detail}</div>}
        {row.decision === null && isPlanPermission ? (
          <div className={styles.permissionButtons}>
            <button type="button" className={`${styles.permissionButton} ${styles.allow}`} onClick={approveEdits}>
              [y] approve · accept edits
            </button>
            <button type="button" className={`${styles.permissionButton} ${styles.allowSession}`} onClick={approveAsk}>
              [a] approve · keep asking
            </button>
            <button type="button" className={`${styles.permissionButton} ${styles.deny}`} onClick={toggleFeedback}>
              [n] feedback
            </button>
            {feedbackOpen && (
              <input
                className={styles.feedbackInput}
                value={feedbackText}
                onChange={(e) => setFeedbackText(e.target.value)}
                onKeyDown={submitFeedback}
                placeholder="feedback, enter to deny"
                autoFocus
              />
            )}
          </div>
        ) : row.decision === null ? (
          <div className={styles.permissionButtons}>
            <button type="button" className={`${styles.permissionButton} ${styles.allow}`} onClick={resolveAllow}>
              [y] allow
            </button>
            <button type="button" className={`${styles.permissionButton} ${styles.allowSession}`} onClick={resolveAllowSession}>
              [a] allow for session
            </button>
            <button type="button" className={`${styles.permissionButton} ${styles.deny}`} onClick={resolveDeny}>
              [n] deny
            </button>
          </div>
        ) : (
          <div className={styles.permissionDecision}>{DECISION_LABEL[row.decision]}</div>
        )}
      </div>
    );
  } else if (row.kind === 'turn') {
    const label = turnFooterLabel(row);
    const tooltip = turnFooterTooltip(row);
    content = (
      <div className={styles.gutterRow}>
        <span className={styles.bulletDim}></span>
        <div className={styles.gutterContent}>
          <div className={styles.turnFooter} title={tooltip || undefined}>
            {'✻'} {label}
          </div>
        </div>
      </div>
    );
  } else if (row.kind === 'interrupted') {
    const label = appearance === 'chat' ? stoppedLabel(row) : interruptedFooterLabel(row);
    content = (
      <div className={styles.gutterRow}>
        <span className={styles.bulletDim}></span>
        <div className={styles.gutterContent}>
          <div className={styles.turnInterrupted}>
            {'✻'} {label}
          </div>
        </div>
      </div>
    );
  } else if (row.kind === 'todo') {
    content = (
      <div className={styles.gutterRow}>
        <span className={styles.bulletDim}>●</span>
        <div className={styles.todoList}>
          {row.items.map((item, index) => (
            <div key={index} className={item.status === 'completed' ? styles.todoDone : item.status === 'in_progress' ? styles.todoActive : styles.todoPending}>
              <span className={styles.todoGlyph}>{TODO_GLYPHS[item.status]}</span>
              <span className={styles.todoText}>{item.text}</span>
            </div>
          ))}
        </div>
      </div>
    );
  } else if (row.kind === 'plan') {
    content = (
      <div className={styles.gutterRow}>
        <span className={styles.bulletDim}>●</span>
        <div className={styles.gutterContent}>
          <div className={styles.planLabel}>plan</div>
          <MarkdownText text={row.text} cwd={cwd} />
        </div>
      </div>
    );
  } else if (row.kind === 'compacted') {
    content = (
      <div className={styles.compacted}>
        {'── '}
        context compacted
        {row.preTokens !== null ? ` · ${formatTokens(row.preTokens)} tokens` : ''}
        {' ──'}
      </div>
    );
  } else if (row.kind === 'notice') {
    content = (
      <div className={styles.gutterRow}>
        <span className={styles.bulletDim}>‣</span>
        <div className={styles.noticeText}>{row.text}</div>
      </div>
    );
  } else if (row.kind === 'question') {
    content = (
      <QuestionBlock
        requestId={row.requestId}
        questions={row.questions}
        resolved={row.resolved}
        answers={questionAnswer}
        onAnswer={onAnswer}
      />
    );
  } else if (row.kind === 'error') {
    const hint = errorHint(row.errorClass, row.resetsAt);
    content = (
      <div className={styles.gutterRow}>
        <span className={styles.bulletError}>●</span>
        <div className={`${styles.gutterContent} ${styles.errorText}`}>
          {row.message}
          {hint && <span className={styles.errorHint}> · {hint}</span>}
        </div>
      </div>
    );
  }

  return (
    <>
      <div className={`${shellClass}${selected ? ` ${styles.selected}` : ''}`} data-row-id={row.id} onClick={selectClick} onContextMenu={openMenu}>
        {content}
        {!hasFooter && (
          <button type="button" className={styles.copyBtn} onClick={copyClick} aria-label="Copy row">
            <Copy size={12} strokeWidth={2} />
          </button>
        )}
      </div>
      {menu && <ContextMenu x={menu.x} y={menu.y} items={menu.items} onClose={closeMenu} />}
    </>
  );
};

export default React.memo(LogRow);
