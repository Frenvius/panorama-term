import type { ThemedToken } from 'shiki';
import type { DiffLine } from '~/usecase/util/chatDiff';

import React from 'react';

import { highlight } from '~/usecase/service/highlight';

import styles from './styles.module.scss';

interface InlineDiffProps {
  lang: string;
  lines: DiffLine[];
  overflow: number;
}

interface DiffTokens {
  removed: ThemedToken[][];
  added: ThemedToken[][];
}

const joinKind = (lines: DiffLine[], kind: DiffLine['kind']) =>
  lines
    .filter((line) => line.kind === kind)
    .map((line) => line.text)
    .join('\n');

const InlineDiff = ({ lang, lines, overflow }: InlineDiffProps) => {
  const [tokens, setTokens] = React.useState<DiffTokens | null>(null);
  const removed = React.useMemo(() => joinKind(lines, '-'), [lines]);
  const added = React.useMemo(() => joinKind(lines, '+'), [lines]);

  React.useEffect(() => {
    let alive = true;
    setTokens(null);
    Promise.all([highlight(removed, lang), highlight(added, lang)]).then(
      ([removedTokens, addedTokens]) => alive && setTokens({ removed: removedTokens, added: addedTokens })
    );
    return () => {
      alive = false;
    };
  }, [removed, added, lang]);

  let removedIndex = 0;
  let addedIndex = 0;

  return (
    <div className={styles.diff}>
      {lines.map((line, i) => {
        const lineTokens =
          line.kind === '+' ? tokens?.added[addedIndex++] : line.kind === '-' ? tokens?.removed[removedIndex++] : undefined;
        const lineClass = line.kind === '+' ? styles.add : line.kind === '-' ? styles.del : styles.ctx;
        return (
          <div key={i} className={lineClass}>
            <span className={styles.marker}>{line.kind}</span>
            <span className={styles.text}>
              {lineTokens
                ? lineTokens.map((token, j) => (
                    <span key={j} style={{ color: token.color, fontStyle: token.fontStyle === 1 ? 'italic' : undefined }}>
                      {token.content}
                    </span>
                  ))
                : line.text}
            </span>
          </div>
        );
      })}
      {overflow > 0 && <div className={styles.overflow}>... {overflow} more line{overflow === 1 ? '' : 's'}</div>}
    </div>
  );
};

export default InlineDiff;
