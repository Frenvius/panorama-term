import styles from './styles.module.scss';

type RevertRestore = 'files' | 'conversation' | 'both';

interface RevertChoiceProps {
  turn: number;
  conversationSupported: boolean;
  onConfirm: (restore: RevertRestore) => void;
  onCancel: () => void;
}

const RevertChoice = ({ turn, conversationSupported, onConfirm, onCancel }: RevertChoiceProps) => {
  const confirmFiles = () => onConfirm('files');
  const confirmConversation = () => onConfirm('conversation');
  const confirmBoth = () => onConfirm('both');

  return (
    <div className={styles.revert}>
      <span className={styles.label}>revert turn {turn}:</span>
      <button type="button" className={styles.button} onClick={confirmFiles}>
        [files]
      </button>
      {conversationSupported && (
        <button type="button" className={styles.button} onClick={confirmConversation}>
          [conversation]
        </button>
      )}
      {conversationSupported && (
        <button type="button" className={styles.button} onClick={confirmBoth}>
          [both]
        </button>
      )}
      <button type="button" className={styles.cancel} onClick={onCancel}>
        [esc]
      </button>
    </div>
  );
};

export default RevertChoice;