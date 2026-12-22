import type { RunSummary } from '~/domain/interfaces/orch.interface';

import React from 'react';
import { ChevronDown } from 'lucide-react';

import styles from './styles.module.scss';
import ScrollArea from '~/components/commons/ScrollArea';
import { boardRowMeta, boardStateOf } from '~/usecase/util/boardState';

interface ArchivedBoardsProps {
  runs: RunSummary[];
  onOpen: (runId: string) => void;
  onRestore: (runId: string) => void;
}

const ArchivedBoards = ({ runs, onOpen, onRestore }: ArchivedBoardsProps) => {
  const [open, setOpen] = React.useState(false);

  const toggleOpen = () => setOpen((v) => !v);

  return (
    <div className={styles.root}>
      <button type="button" className={styles.toggle} aria-expanded={open} onClick={toggleOpen}>
        <span>Archived ({runs.length})</span>
        <ChevronDown size={11} strokeWidth={2} className={`${styles.caret} ${open ? styles.caretOpen : ''}`} />
      </button>
      {open && (
        <ScrollArea className={styles.list}>
          {runs.map((s) => (
            <div key={s.run.id} className={styles.item}>
              <button type="button" className={styles.itemMain} onClick={() => onOpen(s.run.id)}>
                <span className={styles.dot} data-state={boardStateOf(s)} />
                <span className={styles.itemBody}>
                  <span className={styles.itemTitle}>{s.run.title}</span>
                  <span className={styles.itemMeta}>{boardRowMeta(s)}</span>
                </span>
              </button>
              <button type="button" className={styles.restoreBtn} onClick={() => onRestore(s.run.id)}>
                Restore
              </button>
            </div>
          ))}
        </ScrollArea>
      )}
    </div>
  );
};

export default ArchivedBoards;
