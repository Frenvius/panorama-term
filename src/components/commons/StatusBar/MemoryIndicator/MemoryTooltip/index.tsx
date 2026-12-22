import type { MemoryUsage } from '~/domain/interfaces/memory.interface';

import React from 'react';

import { formatMemory } from '~/usecase/util/memory';

import styles from './styles.module.scss';

interface MemoryTooltipProps {
  usage: MemoryUsage;
}

const MemoryTooltip = ({ usage }: MemoryTooltipProps) => {
  const sections = [
    {
      title: 'Panorama',
      rows: [
        { label: 'App', bytes: usage.app },
        { label: 'Services', bytes: usage.services },
        { label: 'Terminals', bytes: usage.terminals }
      ]
    },
    {
      title: 'System',
      rows: [
        { label: 'Used', bytes: usage.systemUsed },
        { label: 'Max', bytes: usage.systemTotal }
      ]
    }
  ];

  return (
    <span role="tooltip" className={styles.tooltip}>
      {sections.map(({ rows, title }) => (
        <React.Fragment key={title}>
          <span className={styles.title}>{title}</span>
          {rows.map(({ label, bytes }) => (
            <React.Fragment key={label}>
              <span className={styles.name}>{label}:</span>
              <span className={styles.value}>{formatMemory(bytes)}</span>
            </React.Fragment>
          ))}
        </React.Fragment>
      ))}
    </span>
  );
};

export default MemoryTooltip;
