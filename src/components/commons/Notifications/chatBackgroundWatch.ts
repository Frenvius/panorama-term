import React from 'react';

import { lastAssistantText } from '~/usecase/util/chatFormat';
import { chatNotification } from '~/usecase/util/chatNotify';
import { reportChatEvent } from '~/usecase/util/tileActivity';
import { chatAgentStatus, setAgentStatus } from '~/usecase/util/agentStatus';
import { backgroundChatTargets } from '~/usecase/util/backgroundTargets';
import { notifyBackground } from '~/components/commons/Notifications/bridge';
import { spacesService, getSpacesVersion, subscribeSpaces } from '~/usecase/service/spaces.service';
import { openChatSessionConnection, sendChatFrame } from '~/adapter/chatSession/chatSession.client';
import { isTerminalLive, getLiveVersion, subscribeLiveTerminals } from '~/usecase/util/liveTerminals';

import type { ChatServerFrame, ChatSessionEvent } from '~/domain/interfaces/chatSession.interface';
import type { ChatWatchTarget } from '~/usecase/util/backgroundTargets';

const SETTLE_MS = 1000;

const openChatWatch = (target: ChatWatchTarget): WebSocket => {
  let lastSeq = 0;
  let turnEvents: ChatSessionEvent[] = [];

  const onFrame = (frame: ChatServerFrame) => {
    if (frame.type === 'snapshot' || frame.type === 'session') setAgentStatus(target.tileId, chatAgentStatus(frame.session.status));
    if (frame.type === 'snapshot') {
      lastSeq = frame.events.reduce((max, wire) => Math.max(max, wire.seq ?? 0), lastSeq);
      return;
    }
    if (frame.type !== 'events') return;
    for (const wire of frame.events) {
      if (wire.seq != null) {
        if (wire.seq <= lastSeq) continue;
        lastSeq = wire.seq;
      }
      if (wire.event.type === 'turn_started') turnEvents = [];
      turnEvents.push(wire.event);
      reportChatEvent(target.tileId, wire.event, () => lastAssistantText(turnEvents));
      const notification = chatNotification(wire.event, () => lastAssistantText(turnEvents));
      if (!notification) continue;
      notifyBackground({ tileId: target.tileId, spaceId: target.spaceId }, notification.kind, notification.text, target.title);
    }
  };

  const ws = openChatSessionConnection({ onFrame, onClose: () => undefined });
  ws.onopen = () => {
    sendChatFrame(ws, { type: 'open', sessionId: target.sessionId, cwd: target.cwd });
  };
  return ws;
};

export const useBackgroundChatNotify = (): void => {
  const [targets, setTargets] = React.useState<ChatWatchTarget[]>([]);
  const watchers = React.useRef(new Map<string, { ws: WebSocket; target: ChatWatchTarget }>());
  const liveVersion = React.useSyncExternalStore(subscribeLiveTerminals, getLiveVersion);
  const spacesVersion = React.useSyncExternalStore(subscribeSpaces, getSpacesVersion);

  React.useEffect(() => {
    let stale = false;
    void spacesService.allSpaces().then((all) => {
      if (!stale) setTargets(backgroundChatTargets(all));
    });
    return () => {
      stale = true;
    };
  }, [spacesVersion]);

  React.useEffect(() => {
    const wanted = new Map(targets.filter((t) => !isTerminalLive(t.tileId)).map((t) => [t.tileId, t]));
    for (const [tileId, target] of wanted) {
      const existing = watchers.current.get(tileId);
      if (existing && existing.target.sessionId !== target.sessionId) {
        existing.ws.close();
        watchers.current.delete(tileId);
      } else if (existing) Object.assign(existing.target, target);
      if (!watchers.current.has(tileId)) watchers.current.set(tileId, { target, ws: openChatWatch(target) });
    }
    const timer = setTimeout(() => {
      for (const [tileId, { ws }] of watchers.current) {
        if (wanted.has(tileId)) continue;
        watchers.current.delete(tileId);
        ws.close();
      }
    }, SETTLE_MS);
    return () => clearTimeout(timer);
  }, [targets, liveVersion]);

  React.useEffect(() => {
    const open = watchers.current;
    return () => {
      open.forEach(({ ws }) => ws.close());
      open.clear();
    };
  }, []);
};
