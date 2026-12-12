import type { ChatTurnDiff } from '~/domain/interfaces/chatSession.interface';

import React from 'react';

import InlineDiff from '../InlineDiff';
import { langOf } from '~/usecase/util/diff';
import { patchDiffLines } from '~/usecase/util/chatFormat';
import { turnDiffService } from '~/usecase/service/turnDiff.service';

import styles from './styles.module.scss';

interface TurnDiffProps {
  sessionId: string;
  turn: number;
}

const TurnDiff = ({ sessionId, turn }: TurnDiffProps) => {
  const [diff, setDiff] = React.useState<ChatTurnDiff | null>(null);
  const [failed, setFailed] = React.useState(false);

  React.useEffect(() => {
    let alive = true;
    setDiff(null);
    setFailed(false);
    turnDiffService
      .get(sessionId, turn)
      .then((result) => alive && setDiff(result))
      .catch(() => alive && setFailed(true));
    return () => {
      alive = false;
    };
  }, [sessionId, turn]);

  if (failed) return <div className={styles.unavailable}>turn diff unavailable</div>;
  if (diff === null) return <div className={styles.loading}>loading diff...</div>;

  return (
    <div className={styles.turnDiff}>
      {diff.files.map((file, index) => {
        const { lines, overflow } = patchDiffLines(file.patch);
        return (
          <div key={index} className={styles.fileBlock}>
            <div className={styles.filePath}>
              {file.status} {file.path}
            </div>
            <InlineDiff lang={langOf(file.path)} lines={lines} overflow={overflow} />
          </div>
        );
      })}
      {diff.files.length === 0 && <div className={styles.empty}>no file changes</div>}
      {diff.truncated && <div className={styles.truncated}>diff truncated</div>}
    </div>
  );
};

export default TurnDiff;