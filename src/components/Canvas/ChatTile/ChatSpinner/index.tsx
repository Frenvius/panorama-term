import type { HookWait } from '~/usecase/converter/chatSession.converter';

import React from 'react';
import { Square } from 'lucide-react';

import { spinnerGlyph, spinnerVerb } from '~/usecase/util/chatFormat';

import styles from './styles.module.scss';

interface ChatSpinnerProps {
  runningSince: number | null;
  compacting?: boolean;
  hookWait?: HookWait | null;
  onStop?: () => void;
}

const HOOK_LABEL_DELAY_MS = 1000;

const ChatSpinner = ({ runningSince, compacting, hookWait, onStop }: ChatSpinnerProps) => {
  const [tick, setTick] = React.useState(0);

  React.useEffect(() => {
    const id = setInterval(() => setTick((t) => t + 1), 500);
    return () => clearInterval(id);
  }, []);

  const elapsedSecs = runningSince !== null ? Math.max(0, Math.floor((Date.now() - runningSince) / 1000)) : 0;

  const slowHook = hookWait && Date.now() - hookWait.since >= HOOK_LABEL_DELAY_MS ? hookWait.hook : null;
  const activity = slowHook ? `Running ${slowHook} hook` : spinnerVerb(tick);

  return (
    <div className={styles.spinner}>
      <span className={styles.glyph}>{spinnerGlyph(tick)}</span>
      <span>
        {compacting ? 'Compacting' : activity}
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
