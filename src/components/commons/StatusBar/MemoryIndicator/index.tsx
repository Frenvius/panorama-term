import { useMemoryUsage } from '~/usecase/hooks/useMemoryUsage';
import { formatGb, memoryPercent, panoramaMemory } from '~/usecase/util/memory';
import MemoryTooltip from '~/components/commons/StatusBar/MemoryIndicator/MemoryTooltip';

import styles from './styles.module.scss';

const MemoryIndicator = () => {
  const usage = useMemoryUsage();

  if (!usage) return null;

  const { systemUsed, systemTotal } = usage;
  const panorama = panoramaMemory(usage);

  return (
    <span className={styles.root}>
      <span className={styles.bar}>
        <span className={styles.system} style={{ width: `${memoryPercent(systemUsed, systemTotal)}%` }} />
        <span className={styles.panorama} style={{ width: `${memoryPercent(panorama, systemTotal)}%` }} />
        <span className={styles.label}>
          {formatGb(panorama)} of {formatGb(systemTotal)} GB
        </span>
      </span>
      <MemoryTooltip usage={usage} />
    </span>
  );
};

export default MemoryIndicator;
