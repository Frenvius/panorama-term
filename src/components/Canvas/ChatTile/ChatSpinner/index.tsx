import React from 'react';

import { spinnerGlyph, spinnerVerb } from '~/usecase/util/chatFormat';

import styles from './styles.module.scss';

interface ChatSpinnerProps {
  runningSince: number | null;
  compacting?: boolean;
}

const ChatSpinner = ({ runningSince, compacting }: ChatSpinnerProps) => {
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
    </div>
  );
};

export default ChatSpinner;
