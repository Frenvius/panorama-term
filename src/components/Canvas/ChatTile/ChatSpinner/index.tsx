import type { ChatAppearance } from '~/usecase/util/chatAppearance';
import type { HookWait } from '~/usecase/converter/chatSession.converter';

import React from 'react';
import { Square } from 'lucide-react';

import { formatDuration, spinnerGlyph, spinnerVerb } from '~/usecase/util/chatFormat';

import styles from './styles.module.scss';

interface ChatSpinnerProps {
  appearance: ChatAppearance;
  runningSince: number | null;
  compacting?: boolean;
  hookWait?: HookWait | null;
  onStop?: () => void;
}

const HOOK_LABEL_DELAY_MS = 1000;

const ChatSpinner = ({ appearance, runningSince, compacting, hookWait, onStop }: ChatSpinnerProps) => {
  const [tick, setTick] = React.useState(0);

  React.useEffect(() => {
    const id = setInterval(() => setTick((t) => t + 1), 500);
    return () => clearInterval(id);
  }, []);

  const elapsed = runningSince !== null ? Math.max(0, Date.now() - runningSince) : 0;

  const slowHook = hookWait && Date.now() - hookWait.since >= HOOK_LABEL_DELAY_MS ? hookWait.hook : null;
  const special = compacting ? 'Compacting' : slowHook ? `Running ${slowHook} hook` : null;
  const label =
    appearance === 'chat'
      ? `${special ?? 'Working'} for ${formatDuration(elapsed)}`
      : `${special ?? spinnerVerb(tick)}… (${Math.floor(elapsed / 1000)}s)`;

  return (
    <div className={styles.spinner} data-appearance={appearance}>
      <span className={styles.glyph}>{spinnerGlyph(tick)}</span>
      <span>{label}</span>
      {onStop ? (
        <button type="button" className={styles.stop} onClick={onStop} aria-label="Stop" title="Stop (Esc)">
          <Square size={10} strokeWidth={2.5} fill="currentColor" />
        </button>
      ) : null}
    </div>
  );
};

export default ChatSpinner;
