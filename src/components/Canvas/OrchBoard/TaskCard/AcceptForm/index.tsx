import React from 'react';

import styles from '~/components/Canvas/OrchBoard/TaskCard/ReopenForm/styles.module.scss';

interface AcceptFormProps {
  onSubmit: (note: string) => void;
  onCancel: () => void;
  submitting: boolean;
}

const AcceptForm = ({ onSubmit, onCancel, submitting }: AcceptFormProps) => {
  const [note, setNote] = React.useState('');

  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = note.trim();
    if (!trimmed) return;
    onSubmit(trimmed);
  };

  const handleChange = (e: React.ChangeEvent<HTMLTextAreaElement>) => setNote(e.target.value);

  return (
    <form className={styles.form} onSubmit={handleSubmit}>
      <textarea
        autoFocus
        rows={2}
        value={note}
        placeholder="What you verified (required)"
        className={styles.textarea}
        onChange={handleChange}
      />
      <div className={styles.actions}>
        <button type="button" className={styles.cancelBtn} onClick={onCancel}>Cancel</button>
        <button type="submit" className={styles.submitBtn} disabled={submitting || !note.trim()}>
          {submitting ? 'Accepting...' : 'Accept'}
        </button>
      </div>
    </form>
  );
};

export default AcceptForm;
