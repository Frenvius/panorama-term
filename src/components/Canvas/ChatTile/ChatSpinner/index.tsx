import React from 'react';
import { Square } from 'lucide-react';

import { spinnerGlyph, spinnerVerb } from '~/usecase/util/chatFormat';

import styles from './styles.module.scss';

interface ChatSpinnerProps {
  runningSince: number | null;
  compacting?: boolean;
  onStop?: () => void;
}

const ChatSpinner = ({ runningSince, compacting, onStop }: ChatSpinnerProps) => {
  const [tick, setTick] = React.useState(0);

  React.useEffect(() => {
    const id = setInterval(() => setTick((t) => t + 1), 500);
    return () => clearInterval(id);
  }, []);

  const elapsedSecs = runningSince !== null ? Math.max(0, Math.floor((Date.now() - runningSince) / 1000)) : 0;

  return (
    <div className={styles.spinner}>
      <span className={styles.glyph}>{spinnerGlyph(tick)}</span>
      <span>
        {compacting ? 'Compacting' : spinnerVerb(tick)}
        {'…'} ({elapsedSecs}s)
      </span>
      {onStop ? (
        <button type="button" className={styles.stop} onClick={onStop} aria-label="Stop" title="Stop (Esc)">
          <Square size={10} strokeWidth={2.5} fill="currentColor" />
        </button>
      ) : null}
    </div>
  );
};

export default ChatSpinner;
