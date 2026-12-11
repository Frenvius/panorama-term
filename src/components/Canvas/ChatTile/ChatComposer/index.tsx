import type { ChatTileContext, ChatImageChip } from '../types';

import React from 'react';

import { writeTempImage } from '~/adapter/clipboard/clipboard.client';
import { showToast } from '~/usecase/util/toasts';
import styles from './styles.module.scss';

interface ChatComposerProps {
  chat: ChatTileContext;
  providerLabel: string;
  composerFocusRef: React.RefObject<(() => void) | null>;
}

const MAX_LINES = 6;

const extForType = (type: string): string => {
  if (type === 'image/jpeg') return 'jpg';
  if (type === 'image/gif') return 'gif';
  if (type === 'image/webp') return 'webp';
  return 'png';
};

const ChatComposer = ({ chat, providerLabel, composerFocusRef }: ChatComposerProps) => {
  const [text, setText] = React.useState('');
  const textareaRef = React.useRef<HTMLTextAreaElement | null>(null);
  const imgSeqRef = React.useRef(0);

  React.useEffect(() => {
    composerFocusRef.current = () => textareaRef.current?.focus();
    return () => {
      composerFocusRef.current = null;
    };
  }, [composerFocusRef]);

  const grow = (el: HTMLTextAreaElement) => {
    el.style.height = 'auto';
    const lineHeight = Number.parseFloat(getComputedStyle(el).lineHeight) || 20;
    el.style.height = `${Math.min(el.scrollHeight, lineHeight * MAX_LINES)}px`;
  };

  const onInput = (e: React.ChangeEvent<HTMLTextAreaElement>) => {
    setText(e.target.value);
    grow(e.target);
  };

  const submit = () => {
    const trimmed = text.trim();
    if (!trimmed && chat.images.length === 0) return;
    chat.send(trimmed);
    setText('');
    const el = textareaRef.current;
    if (el) el.style.height = '';
  };

  const onKeyDown = (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === 'Enter' && !e.shiftKey) {
      e.preventDefault();
      submit();
      return;
    }
    if (e.key === 'Escape' && chat.session?.status === 'running') {
      e.preventDefault();
      e.stopPropagation();
      chat.interrupt();
    }
  };

  const saveImages = async (items: DataTransferItemList) => {
    const chips: ChatImageChip[] = [];
    let index = 0;
    for (const item of Array.from(items)) {
      const blob = item.getAsFile();
      if (!blob) continue;
      imgSeqRef.current += 1;
      const token = `${Date.now()}_${imgSeqRef.current}`;
      try {
        const path = await writeTempImage(blob, token);
        chips.push({ path, name: path.split(/[\\/]/).pop() ?? `image-${index}.${extForType(blob.type)}` });
      } catch {
        showToast({ kind: 'error', message: 'Image paste failed' });
      }
      index += 1;
    }
    if (chips.length > 0) chat.addImages(chips);
  };

  const onPaste = (e: React.ClipboardEvent<HTMLTextAreaElement>) => {
    const hasImage = Array.from(e.clipboardData.items).some((item) => item.type.startsWith('image/'));
    if (!hasImage) return;
    if (e.clipboardData.getData('text/plain')) return;
    e.preventDefault();
    void saveImages(e.clipboardData.items);
  };

  return (
    <div className={styles.composer} data-chat-composer>
      <textarea
        ref={textareaRef}
        className={styles.input}
        value={text}
        onChange={onInput}
        onKeyDown={onKeyDown}
        onPaste={onPaste}
        placeholder={`Tell ${providerLabel} what to do...`}
        rows={1}
      />
    </div>
  );
};

export default ChatComposer;