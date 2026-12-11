import type { ChatHandoff } from '../../types';

import React from 'react';

import styles from './styles.module.scss';
import { PROVIDER_ICON } from '../../constants';

interface HandoffNoticeProps {
  handoff: ChatHandoff;
}

const HandoffNotice = ({ handoff }: HandoffNoticeProps) => {
  const ToIcon = PROVIDER_ICON[handoff.to.provider];
  return (
    <div className={styles.line}>
      <span className={styles.glyph}>{'⤷'}</span>
      <span>next turn on</span>
      <span className={styles.target}>
        <ToIcon size={12} />
        {handoff.to.model}
      </span>
      <span className={styles.source}>context carried from {handoff.from.model}</span>
    </div>
  );
};

export default React.memo(HandoffNotice);
