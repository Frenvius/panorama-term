import React from 'react';

import Button from '~/components/commons/Settings/Button';
import { Input } from '~/components/commons/Settings/Field';

import styles from './styles.module.scss';

interface PortControlProps {
  port: number;
  defaultPort: number;
  onApply: (value: string) => void;
}

const PortControl = ({ port, defaultPort, onApply }: PortControlProps) => {
  const [draft, setDraft] = React.useState(String(port));

  React.useEffect(() => {
    setDraft(String(port));
  }, [port]);

  const applyPort = (e: React.FormEvent) => {
    e.preventDefault();
    onApply(draft.trim());
  };

  const resetPort = () => onApply('');

  return (
    <form className={styles.portControl} onSubmit={applyPort}>
      <div className={styles.portInput}>
        <Input value={draft} onChange={setDraft} ariaLabel="Connection port" />
      </div>
      <Button type="submit" size="sm" disabled={draft.trim() === String(port)}>Apply</Button>
      {port !== defaultPort && (
        <Button variant="ghost" size="sm" onClick={resetPort}>Reset</Button>
      )}
    </form>
  );
};

export default PortControl;
