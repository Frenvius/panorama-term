import type { ChatPermissionWireDecision } from '../../types';
import type { ChatLogRow } from '~/usecase/converter/chatSession.converter';

import React from 'react';
import { Copy } from 'lucide-react';

import { openUrl } from '~/adapter/shell/shell.client';
import CodeBlock from '~/components/MarkdownView/CodeBlock';
import { renderMarkdown } from '~/usecase/util/markdownRender';
import {
  DECISION_LABEL,
  fileEditDiffs,
  formatTokens,
  rateLimitText,
  toolGlyph,
  toolInputText,
  turnFooterText
} from '../../constants';
import styles from './styles.module.scss';

interface LogRowProps {
  row: ChatLogRow;
  selected: boolean;
  expanded: boolean;
  onSelect: () => void;
  onToggleExpand: () => void;
  onCopy: () => void;
  onResolve: (decision: ChatPermissionWireDecision) => void;
}

const followLink = (e: React.MouseEvent<HTMLAnchorElement>) => {
  e.preventDefault();
  openUrl(e.currentTarget.getAttribute('href') ?? '');
};

const SLOTS = {
  code: (lang: string, text: string, key: string) => <CodeBlock key={key} lang={lang} code={text} />,
  image: (src: string, alt: string, key: string) => <img key={key} src={src} alt={alt} className={styles.mdImage} />,
  link: (href: string, children: React.ReactNode, key: string) => (
    <a key={key} href={href} title={href} onClick={followLink}>
      {children}
    </a>
  )
};

const diffClass = (line: string): string => {
  if (line.startsWith('+') && !line.startsWith('+++')) return styles.diffAdd;
  if (line.startsWith('-') && !line.startsWith('---')) return styles.diffDel;
  if (line.startsWith('@@')) return styles.diffHunk;
  return styles.diffCtx;
};

const PREVIEW_LINES = 12;

const MarkdownText = ({ text }: { text: string }) => {
  const nodes = React.useMemo(() => renderMarkdown(text, SLOTS), [text]);
  return <div className={styles.markdown}>{nodes}</div>;
};

const LogRow = ({ row, selected, expanded, onSelect, onToggleExpand, onCopy, onResolve }: LogRowProps) => {
  const [showAll, setShowAll] = React.useState(false);

  const copyClick = (e: React.MouseEvent) => {
    e.stopPropagation();
    onCopy();
  };

  const toggleExpandClick = (e: React.MouseEvent) => {
    e.stopPropagation();
    onSelect();
    onToggleExpand();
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

  if (row.kind === 'user') {
    content = (
      <div className={styles.body}>
        <span className={styles.userPrefix}>&gt;</span>
        <div className={styles.userText}>{row.text}</div>
      </div>
    );
  } else if (row.kind === 'assistant') {
    content = (
      <div className={styles.body}>
        <MarkdownText text={row.text} />
      </div>
    );
  } else if (row.kind === 'reasoning') {
    content = (
      <div className={styles.body}>
        <div className={styles.reasoning}>
          {row.tokens !== null ? `reasoning (${formatTokens(row.tokens)} tokens)` : 'reasoning'}
        </div>
      </div>
    );
  } else if (row.kind === 'tool') {
    const statusClass = row.status === 'running' ? styles.statusRunning : row.status === 'ok' ? styles.statusOk : styles.statusError;
    const inputText = toolInputText(row.input);
    const diffs = row.toolKind === 'file_edit' ? fileEditDiffs(row.input) : [];
    const lines = row.output.split('\n');
    const hidden = Math.max(0, lines.length - PREVIEW_LINES);
    const visible = showAll ? lines : lines.slice(0, PREVIEW_LINES);
    content = (
      <div className={styles.tool}>
        <button type="button" className={styles.toolHeader} onClick={toggleExpandClick}>
          <span className={styles.chevron}>{expanded ? 'v' : '>'}</span>
          <span className={styles.glyph}>{toolGlyph(row.toolKind)}</span>
          <span className={styles.toolTitle}>{row.title}</span>
          <span className={statusClass}>{row.status}</span>
        </button>
        {expanded && (
          <div className={styles.toolBody}>
            {diffs.length > 0 &&
              diffs.map((entry, i) => (
                <div key={i} className={styles.diff}>
                  {entry.path && <div className={styles.diffPath}>{entry.path}</div>}
                  {entry.diff.split('\n').map((line, j) => (
                    <div key={j} className={diffClass(line)}>
                      {line || ' '}
                    </div>
                  ))}
                </div>
              ))}
            {diffs.length === 0 && inputText && <pre className={styles.toolInput}>{inputText}</pre>}
            {row.output && (
              <pre className={row.status === 'error' ? styles.toolOutputError : styles.toolOutput}>
                {visible.join('\n')}
              </pre>
            )}
            {(hidden > 0 || showAll) && (
              <button type="button" className={styles.toolToggle} onClick={showAll ? showLessClick : showMoreClick}>
                {showAll ? 'show less' : `show more (${hidden} more lines)`}
              </button>
            )}
          </div>
        )}
      </div>
    );
  } else if (row.kind === 'permission') {
    const pending = row.decision === null;
    shellClass = pending ? `${styles.row} ${styles.permissionPending}` : `${styles.row} ${styles.permissionResolved}`;
    content = (
      <div className={styles.permission}>
        <div className={styles.permissionHeader}>
          <span className={pending ? styles.permissionGlyphPending : styles.permissionGlyph}>{toolGlyph(row.toolKind)}</span>
          <span className={styles.permissionTitle}>{row.title}</span>
        </div>
        {row.detail && <div className={styles.permissionDetail}>{row.detail}</div>}
        {row.decision === null ? (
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
    const footer = turnFooterText(row);
    if (!footer) return null;
    content = (
      <div className={styles.body}>
        <div className={styles.turnFooter}>{footer}</div>
      </div>
    );
  } else if (row.kind === 'interrupted') {
    content = (
      <div className={styles.body}>
        <div className={styles.dimLine}>interrupted</div>
      </div>
    );
  } else if (row.kind === 'rateLimit') {
    content = (
      <div className={styles.body}>
        <div className={styles.dimLine}>{rateLimitText(row)}</div>
      </div>
    );
  } else if (row.kind === 'error') {
    content = (
      <div className={styles.errorLine}>
        ! {row.message}
      </div>
    );
  }

  return (
    <div className={`${shellClass}${selected ? ` ${styles.selected}` : ''}`} onClick={onSelect}>
      {content}
      <button type="button" className={styles.copyBtn} onClick={copyClick} aria-label="Copy row">
        <Copy size={12} strokeWidth={2} />
      </button>
    </div>
  );
};

export default LogRow;