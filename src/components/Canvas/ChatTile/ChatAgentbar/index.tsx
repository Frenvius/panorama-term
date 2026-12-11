import type { ChatAgentSelection, ChatCatalog, ChatEffort } from '~/domain/interfaces/chatSession.interface';
import type { ChatTileContext } from '../types';

import React from 'react';
import { Brain, ChevronDown, Sparkles, X } from 'lucide-react';

import { EFFORTS, PERMISSION_MODES, PROVIDER_ICON } from '../constants';
import ModelPicker from '../ModelPicker';
import ChatComposer from '../ChatComposer';
import styles from './styles.module.scss';

interface ChatAgentbarProps {
  chat: ChatTileContext;
  providerLabel: string;
  composerFocusRef: React.RefObject<(() => void) | null>;
}

const usePopoverClose = (open: boolean, close: () => void) => {
  React.useEffect(() => {
    if (!open) return;
    const onDown = (e: PointerEvent) => {
      if (!(e.target as HTMLElement).closest('[data-chat-popover]')) close();
    };
    document.addEventListener('pointerdown', onDown);
    return () => document.removeEventListener('pointerdown', onDown);
  }, [open, close]);
};

const modelEfforts = (catalog: ChatCatalog | null, selection: ChatAgentSelection): ChatEffort[] | null => {
  const provider = catalog?.providers.find((p) => p.provider === selection.provider);
  const model = provider?.models.find((m) => m.id === selection.model);
  return model?.efforts ?? null;
};

const EffortChip = ({ chat }: { chat: ChatTileContext }) => {
  const [open, setOpen] = React.useState(false);
  const close = React.useCallback(() => setOpen(false), []);
  usePopoverClose(open, close);
  const allowed = modelEfforts(chat.catalog, chat.selection);
  const options = allowed ? EFFORTS.filter((e) => allowed.includes(e.value)) : EFFORTS;
  const current = EFFORTS.find((e) => e.value === chat.selection.effort);
  const tone = current ? styles[current.tone] : styles.muted;

  const pick = (value: ChatEffort) => {
    chat.changeSelection({ effort: value });
    close();
  };

  return (
    <div className={styles.chipWrap} data-chat-popover>
      <button type="button" className={`${styles.chip} ${tone}`} onClick={() => setOpen((v) => !v)} aria-label="Effort">
        <Brain size={13} strokeWidth={2} />
        {current?.label ?? ''}
      </button>
      {open && (
        <div className={styles.menu}>
          {options.map((option) => (
            <button
              type="button"
              key={option.value}
              className={`${styles.menuItem} ${chat.selection.effort === option.value ? styles.menuActive : ''}`}
              onClick={() => pick(option.value)}
            >
              {option.label}
            </button>
          ))}
        </div>
      )}
    </div>
  );
};

const PermissionChip = ({ chat }: { chat: ChatTileContext }) => {
  const [open, setOpen] = React.useState(false);
  const close = React.useCallback(() => setOpen(false), []);
  usePopoverClose(open, close);
  const current = PERMISSION_MODES.find((m) => m.value === chat.selection.permissionMode);
  const tone = current ? styles[current.tone] : styles.muted;

  const pick = (value: ChatAgentSelection['permissionMode']) => {
    chat.changeSelection({ permissionMode: value });
    close();
  };

  return (
    <div className={styles.chipWrap} data-chat-popover>
      <button type="button" className={`${styles.chip} ${tone}`} onClick={() => setOpen((v) => !v)} aria-label="Permission mode">
        <Sparkles size={13} strokeWidth={2} />
        {current?.label ?? ''}
      </button>
      {open && (
        <div className={styles.menu}>
          {PERMISSION_MODES.map((option) => (
            <button
              type="button"
              key={option.value}
              className={`${styles.menuItem} ${chat.selection.permissionMode === option.value ? styles.menuActive : ''}`}
              onClick={() => pick(option.value)}
            >
              {option.label}
            </button>
          ))}
        </div>
      )}
    </div>
  );
};

const AccountChip = ({ chat }: { chat: ChatTileContext }) => {
  const accounts = chat.catalog?.providers.find((p) => p.provider === chat.selection.provider)?.accounts ?? [];
  const [open, setOpen] = React.useState(false);
  const close = React.useCallback(() => setOpen(false), []);
  usePopoverClose(open, close);
  if (accounts.length <= 1) return null;
  const current = accounts.find((a) => a.id === chat.selection.account);

  const pick = (id: string) => {
    chat.changeSelection({ account: id });
    close();
  };

  return (
    <div className={styles.chipWrap} data-chat-popover>
      <button type="button" className={`${styles.chip} ${styles.muted}`} onClick={() => setOpen((v) => !v)} aria-label="Account">
        {current?.label ?? 'Account'}
      </button>
      {open && (
        <div className={styles.menu}>
          {accounts.map((account) => (
            <button
              type="button"
              key={account.id}
              className={`${styles.menuItem} ${chat.selection.account === account.id ? styles.menuActive : ''}`}
              onClick={() => pick(account.id)}
            >
              {account.label}
            </button>
          ))}
        </div>
      )}
    </div>
  );
};

const ModelChip = ({ chat }: { chat: ChatTileContext }) => {
  const [open, setOpen] = React.useState(false);
  const close = React.useCallback(() => setOpen(false), []);
  usePopoverClose(open, close);
  const provider = chat.catalog?.providers.find((p) => p.provider === chat.selection.provider);
  const model = provider?.models.find((m) => m.id === chat.selection.model);
  const Icon = PROVIDER_ICON[chat.selection.provider];
  const label = chat.selection.model === null ? 'Default' : model?.label ?? chat.selection.model;

  return (
    <div className={styles.chipWrap} data-chat-popover>
      <button type="button" className={styles.chip} onClick={() => setOpen((v) => !v)} aria-label="Model">
        <Icon size={12} />
        <span className={styles.chipLabel}>{label}</span>
        <ChevronDown size={12} strokeWidth={2} />
      </button>
      {open && <ModelPicker chat={chat} onClose={close} />}
    </div>
  );
};

const ChatAgentbar = ({ chat, providerLabel, composerFocusRef }: ChatAgentbarProps) => {
  const Icon = PROVIDER_ICON[chat.selection.provider];
  const provider = chat.catalog?.providers.find((p) => p.provider === chat.selection.provider);
  const accounts = provider?.accounts ?? [];
  const hint =
    chat.pendingPermissionId !== null
      ? '[y] allow · [a] session · [n] deny'
      : chat.session?.status === 'running'
        ? 'Enter send · Shift+Enter newline · Esc interrupt'
        : 'Enter send · Shift+Enter newline';

  const removeChip = (path: string) => {
    chat.removeImage(path);
  };

  return (
    <div className={styles.agentbar}>
      {chat.images.length > 0 && (
        <div className={styles.chips}>
          {chat.images.map((chip) => (
            <span key={chip.path} className={styles.imageChip}>
              {chip.name}
              <button type="button" className={styles.chipRemove} onClick={() => removeChip(chip.path)} aria-label="Remove image">
                <X size={10} strokeWidth={2} />
              </button>
            </span>
          ))}
        </div>
      )}
      <div className={styles.topRow}>
        <span className={styles.providerIcon}>
          <Icon size={14} />
        </span>
        <ChatComposer chat={chat} providerLabel={providerLabel} composerFocusRef={composerFocusRef} />
        <div className={styles.rightGroup}>
          <EffortChip chat={chat} />
          <ModelChip chat={chat} />
        </div>
      </div>
      <div className={styles.hintRow}>
        <span className={styles.hint}>{hint}</span>
        {chat.queued > 0 && <span className={styles.queued}>{chat.queued} queued</span>}
      </div>
      <div className={styles.footer}>
        <PermissionChip chat={chat} />
        {accounts.length > 1 && <AccountChip chat={chat} />}
        <span className={styles.spacer} />
        {chat.lastCost !== null && <span className={styles.costChip}>${chat.lastCost.toFixed(2)}</span>}
      </div>
    </div>
  );
};

export default ChatAgentbar;