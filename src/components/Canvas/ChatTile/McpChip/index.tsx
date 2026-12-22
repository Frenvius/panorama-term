import type { ChatMcpAction, ChatMcpServer } from '~/domain/interfaces/chatSession.interface';

import React from 'react';

import ScrollArea from '~/components/commons/ScrollArea';
import styles from './styles.module.scss';

interface McpChipProps {
  servers: ChatMcpServer[];
  sendMcp: (action: ChatMcpAction) => boolean;
  authenticateMcp: (server: string) => void;
}

const DOT_CLASS: Record<string, string> = {
  connected: styles.dotConnected,
  failed: styles.dotFailed,
  'needs-auth': styles.dotAuth
};

const needsAttention = (server: ChatMcpServer): boolean => server.status === 'failed' || server.status === 'needs-auth';

const toolsLabel = (count: number): string => `${count} ${count === 1 ? 'tool' : 'tools'}`;

const McpChip = ({ servers, sendMcp, authenticateMcp }: McpChipProps) => {
  const [open, setOpen] = React.useState(false);
  const [busy, setBusy] = React.useState<string[]>([]);
  const wrapRef = React.useRef<HTMLDivElement>(null);

  React.useEffect(() => setBusy([]), [servers]);

  React.useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => {
      if (!wrapRef.current?.contains(e.target as Node)) setOpen(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return;
      e.stopPropagation();
      setOpen(false);
    };
    document.addEventListener('mousedown', onDown);
    document.addEventListener('keydown', onKey, true);
    return () => {
      document.removeEventListener('mousedown', onDown);
      document.removeEventListener('keydown', onKey, true);
    };
  }, [open]);

  if (servers.length === 0) return null;

  const counted = servers.filter((s) => s.status !== 'disabled');
  const connected = counted.filter((s) => s.status === 'connected').length;
  const attention = servers.some(needsAttention);

  const toggle = () => {
    if (!open) sendMcp({ kind: 'refresh' });
    setOpen(!open);
  };

  const reconnect = (name: string) => {
    if (sendMcp({ kind: 'reconnect', server: name })) setBusy((prev) => [...prev, name]);
  };

  const signIn = (name: string) => {
    setBusy((prev) => [...prev, name]);
    authenticateMcp(name);
  };

  return (
    <div className={styles.wrap} ref={wrapRef} data-chat-popover>
      <button
        type="button"
        className={styles.chip}
        onClick={toggle}
        aria-expanded={open}
        aria-haspopup="dialog"
        title={attention ? 'Some MCP servers need attention' : 'MCP servers'}
      >
        {attention && <span className={styles.alert} />}
        {`MCP ${connected}/${counted.length}`}
      </button>
      {open && (
        <ScrollArea className={styles.panel} role="dialog" aria-label="MCP servers">
          <div className={styles.title}>MCP servers</div>
          {servers.map((server) => {
            const disabled = server.status === 'disabled';
            const locked = busy.includes(server.name);
            return (
              <div key={server.name} className={styles.row}>
                <span className={`${styles.dot} ${DOT_CLASS[server.status] ?? ''}`} aria-hidden="true" />
                <div className={styles.body}>
                  <div className={styles.line}>
                    <span className={styles.name} title={server.name}>
                      {server.name}
                    </span>
                    {server.scope && <span className={styles.muted}>{server.scope}</span>}
                    {server.status === 'connected' && <span className={styles.muted}>{toolsLabel(server.tools.length)}</span>}
                    {server.status !== 'connected' && <span className={styles.muted}>{server.status}</span>}
                  </div>
                  {server.error && (
                    <span className={styles.error} title={server.error}>
                      {server.error}
                    </span>
                  )}
                </div>
                {server.status === 'needs-auth' && (
                  <button type="button" className={styles.action} disabled={locked} onClick={() => signIn(server.name)}>
                    Sign in
                  </button>
                )}
                {!disabled && (
                  <button type="button" className={styles.action} disabled={locked} onClick={() => reconnect(server.name)}>
                    Reconnect
                  </button>
                )}
              </div>
            );
          })}
        </ScrollArea>
      )}
    </div>
  );
};

export default McpChip;
