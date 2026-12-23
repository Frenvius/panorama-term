import { useAgyAccountSwitch } from '~/usecase/hooks/useAgyAccountSwitch';

import styles from './styles.module.scss';

interface AccountSwitchProps {
  accountId: string;
  onSwitched?: () => void;
}

const AccountSwitch = ({ accountId, onSwitched }: AccountSwitchProps) => {
  const { select, switching } = useAgyAccountSwitch(onSwitched);

  const switchAccount = () => void select(accountId);

  return (
    <button type="button" disabled={switching} onClick={switchAccount} className={styles.button}>
      {switching ? 'Switching...' : 'Switch to this account'}
    </button>
  );
};

export default AccountSwitch;
