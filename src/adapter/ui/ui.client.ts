import type { OrchNotification } from '~/usecase/util/orchNotify';
import type { TileChangeRequest, TileOpenRequest } from '~/domain/interfaces/mobile.interface';

import { SIDECAR_WS } from '~/adapter/pty/sidecar.client';

const RECONNECT_MS = 2000;

type TileOpenHandler = (req: TileOpenRequest) => void;
type TileChangeHandler = (req: TileChangeRequest) => void;
type TileWakeHandler = (tileId: string) => void;
type OrchChangedHandler = (runId: string) => void;
type ConnectHandler = () => void;
type AppUpdateHandler = () => void;
type AccountsSwitchHandler = (event: AccountsSwitchEvent) => void;
type AccountsChangedHandler = () => void;

export interface AccountsSwitchEvent {
  agent: string;
  id: string;
  label?: string;
  tileId?: string;
  source?: string;
  tiles?: { tileId: string; status: string | null; conversationId: string | null }[];
}

export interface ChatDraftEvent {
  at: number;
  text: string;
  tileId: string;
  origin: string;
}

interface DraftSub {
  onDraft: (event: ChatDraftEvent) => void;
  onConnect: ConnectHandler;
}

interface OrchSub {
  onChanged: OrchChangedHandler;
  onConnect: ConnectHandler;
}

interface AccountsSub {
  onSwitch: AccountsSwitchHandler;
  onChanged: AccountsChangedHandler;
}

const tileOpenSubs = new Set<TileOpenHandler>();
const tileChangeSubs = new Set<TileChangeHandler>();
const tileWakeSubs = new Set<TileWakeHandler>();
const orchSubs = new Set<OrchSub>();
const orchNotifySubs = new Set<(event: OrchNotification) => void>();
const appUpdateSubs = new Set<AppUpdateHandler>();
const accountsSubs = new Set<AccountsSub>();
const draftSubs = new Set<DraftSub>();

let ws: WebSocket | null = null;
let reconnectTimer: ReturnType<typeof setTimeout> | undefined;

const totalSubs = (): number =>
  tileOpenSubs.size + tileChangeSubs.size + tileWakeSubs.size + orchSubs.size + orchNotifySubs.size + appUpdateSubs.size + accountsSubs.size + draftSubs.size;

const resyncSubs = (): void => {
  for (const sub of orchSubs) sub.onConnect();
  for (const sub of draftSubs) sub.onConnect();
};

const dispatch = (data: string): void => {
  let msg: { t: string; tileId?: string; cwd?: string; group?: { id: string; title: string }; runId?: string };
  try {
    msg = JSON.parse(data) as typeof msg;
  } catch {
    return;
  }
  if (msg.t === 'ui.resync') {
    resyncSubs();
  } else if (msg.t === 'tile.open') {
    for (const fn of tileOpenSubs) fn(msg as TileOpenRequest);
  } else if (msg.t === 'tile.rename' || msg.t === 'tile.close' || msg.t === 'tile.chat' || msg.t === 'tile.selection') {
    for (const fn of tileChangeSubs) fn(msg as TileChangeRequest);
  } else if (msg.t === 'tile.wake') {
    for (const fn of tileWakeSubs) fn(msg.tileId ?? '');
  } else if (msg.t === 'orch.changed') {
    for (const sub of orchSubs) sub.onChanged(msg.runId ?? '');
  } else if (msg.t === 'orch.notify') {
    for (const fn of orchNotifySubs) fn(msg as unknown as OrchNotification);
  } else if (msg.t === 'chat.draft') {
    for (const sub of draftSubs) sub.onDraft(msg as unknown as ChatDraftEvent);
  } else if (msg.t === 'app.update') {
    for (const fn of appUpdateSubs) fn();
  } else if (msg.t === 'accounts.switch') {
    const ev = msg as unknown as AccountsSwitchEvent;
    for (const sub of accountsSubs) sub.onSwitch(ev);
  } else if (msg.t === 'accounts.changed') {
    for (const sub of accountsSubs) sub.onChanged();
  }
};

export const watchOrchNotifications = (onNotify: (event: OrchNotification) => void): (() => void) => {
  orchNotifySubs.add(onNotify);
  ensureConnected();
  return () => {
    orchNotifySubs.delete(onNotify);
    maybeClose();
  };
};

const connect = (): void => {
  if (totalSubs() === 0) return;
  const socket = new WebSocket(`${SIDECAR_WS}/ui`);
  ws = socket;
  socket.onopen = () => {
    if (ws !== socket) return;
    resyncSubs();
  };
  socket.onmessage = (e) => {
    if (ws === socket && typeof e.data === 'string') dispatch(e.data);
  };
  socket.onclose = () => {
    if (ws !== socket) return;
    ws = null;
    if (totalSubs() > 0) reconnectTimer = setTimeout(connect, RECONNECT_MS);
  };
};

const ensureConnected = (): void => {
  if (!ws && totalSubs() > 0) connect();
};

const maybeClose = (): void => {
  if (totalSubs() === 0) {
    clearTimeout(reconnectTimer);
    ws?.close();
    ws = null;
  }
};

export const watchTileRequests = (onOpen: TileOpenHandler): (() => void) => {
  tileOpenSubs.add(onOpen);
  ensureConnected();
  return () => {
    tileOpenSubs.delete(onOpen);
    maybeClose();
  };
};

export const watchTileChanges = (onChange: TileChangeHandler): (() => void) => {
  tileChangeSubs.add(onChange);
  ensureConnected();
  return () => {
    tileChangeSubs.delete(onChange);
    maybeClose();
  };
};

export const watchWakeRequests = (onWake: TileWakeHandler): (() => void) => {
  tileWakeSubs.add(onWake);
  ensureConnected();
  return () => {
    tileWakeSubs.delete(onWake);
    maybeClose();
  };
};

export const watchOrchEvents = (onChanged: OrchChangedHandler, onConnect: ConnectHandler): (() => void) => {
  const sub: OrchSub = { onChanged, onConnect };
  orchSubs.add(sub);
  ensureConnected();
  return () => {
    orchSubs.delete(sub);
    maybeClose();
  };
};

export const watchChatDrafts = (onDraft: DraftSub['onDraft'], onConnect: ConnectHandler): (() => void) => {
  const sub: DraftSub = { onDraft, onConnect };
  draftSubs.add(sub);
  ensureConnected();
  return () => {
    draftSubs.delete(sub);
    maybeClose();
  };
};

export const watchAppUpdateRequests = (onUpdate: AppUpdateHandler): (() => void) => {
  appUpdateSubs.add(onUpdate);
  ensureConnected();
  return () => {
    appUpdateSubs.delete(onUpdate);
    maybeClose();
  };
};

export const watchAccountsEvents = (onSwitch: AccountsSwitchHandler, onChanged: AccountsChangedHandler): (() => void) => {
  const sub: AccountsSub = { onSwitch, onChanged };
  accountsSubs.add(sub);
  ensureConnected();
  return () => {
    accountsSubs.delete(sub);
    maybeClose();
  };
};
