import type { ChatQueuedPrompt } from '~/domain/interfaces/chatSession.interface';

import React from 'react';
import { CornerDownLeft, Pencil, X } from 'lucide-react';

import ScrollArea from '~/components/commons/ScrollArea';
import styles from './styles.module.scss';

interface ChatQueueProps {
  queue: ChatQueuedPrompt[];
  onEdit: (id: string, text: string) => void;
  onRemove: (id: string) => void;
  onSteer: (id: string) => void;
}

const ChatQueue = ({ queue, onEdit, onRemove, onSteer }: ChatQueueProps) => {
  const [editingId, setEditingId] = React.useState<string | null>(null);
  const [editText, setEditText] = React.useState('');
  const editRef = React.useRef<HTMLTextAreaElement | null>(null);

  React.useEffect(() => {
    if (editingId === null) return;
    if (!queue.some((item) => item.id === editingId)) setEditingId(null);
  }, [editingId, queue]);

  React.useEffect(() => {
    if (editingId === null) return;
    const el = editRef.current;
    if (!el) return;
    el.focus({ preventScroll: true });
    el.setSelectionRange(el.value.length, el.value.length);
  }, [editingId]);

  const startEdit = (item: ChatQueuedPrompt) => {
    setEditingId(item.id);
    setEditText(item.text);
  };

  const cancelEdit = () => setEditingId(null);

  const saveEdit = () => {
    const id = editingId;
    const text = editText.trim();
    setEditingId(null);
    if (id === null || text.length === 0) return;
    onEdit(id, text);
  };

  const changeEditText = (e: React.ChangeEvent<HTMLTextAreaElement>) => setEditText(e.target.value);

  const onEditKeyDown = (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === 'Enter' && !e.shiftKey) {
      e.preventDefault();
      saveEdit();
      return;
    }
    if (e.key === 'Escape') {
      e.preventDefault();
      cancelEdit();
    }
  };

  if (queue.length === 0) return null;

  return (
    <ScrollArea className={styles.queue}>
      {queue.map((item, index) =>
        item.id === editingId ? (
          <div key={item.id} className={`${styles.entry} ${styles.editRow}`}>
            <textarea
              ref={editRef}
              className={styles.editInput}
              value={editText}
              onChange={changeEditText}
              onKeyDown={onEditKeyDown}
              rows={1}
              aria-label="Edit queued prompt"
            />
          </div>
        ) : (
          <div key={item.id} className={`${styles.entry} ${styles.row}`}>
            {queue.length > 1 && <span className={styles.order}>{index + 1}</span>}
            <span className={styles.text}>{item.text}</span>
            <span className={styles.actions}>
              <button
                type="button"
                className={styles.action}
                title="Edit queued prompt"
                aria-label="Edit queued prompt"
                onClick={() => startEdit(item)}
              >
                <Pencil size={11} />
              </button>
              <button
                type="button"
                className={styles.action}
                title="Remove queued prompt"
                aria-label="Remove queued prompt"
                onClick={() => onRemove(item.id)}
              >
                <X size={11} />
              </button>
              <button
                type="button"
                className={styles.action}
                title="Send now into the running turn"
                aria-label="Steer queued prompt now"
                onClick={() => onSteer(item.id)}
              >
                <CornerDownLeft size={11} />
              </button>
            </span>
          </div>
        )
      )}
    </ScrollArea>
  );
};

export default ChatQueue;