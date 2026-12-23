import { usageLevel } from '~/components/commons/StatusBar/constants';

import styles from './styles.module.scss';

interface UsageBarProps {
  used: number;
  wide?: boolean;
}

const UsageBar = ({ used, wide }: UsageBarProps) => {
  const level = usageLevel(used);

  return (
    <span className={wide ? `${styles.track} ${styles.wide}` : styles.track}>
      <span style={{ width: `${used}%` }} className={level ? `${styles.fill} ${styles[level]}` : styles.fill} />
    </span>
  );
};

export default UsageBar;
