import React from 'react';

import styles from './styles.module.scss';

export interface CrossfadeLayerProps {
  active: boolean;
  className?: string;
  children: React.ReactNode;
}

const CrossfadeLayer = ({ active, className, children }: CrossfadeLayerProps) => (
  <div className={className ? `${styles.layer} ${className}` : styles.layer} data-active={active} inert={!active}>
    {children}
  </div>
);

export default CrossfadeLayer;
