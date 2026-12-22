import { emit } from '@tauri-apps/api/event';
import { invoke } from '@tauri-apps/api/core';

import type { NotifyKind } from '~/domain/interfaces/notify.interface';
import { getPref, setPref } from '~/usecase/util/prefs';

export interface TileAlert {
  kind: NotifyKind;
  spaceId: string;
}

const ALERTS_KEY = 'panorama:alerts';

const listeners = new Set<() => void>();

const load = (): Map<string, TileAlert> => {
  try {
    const raw = getPref(ALERTS_KEY);
    if (!raw) return new Map();
    const parsed = JSON.parse(raw) as Record<string, NotifyKind | { kind: NotifyKind; spaceId?: string; tabId?: string }>;
    const entries = Object.entries(parsed).map<[string, TileAlert]>(([id, value]) => {
      if (typeof value === 'string') return [id, { kind: value, spaceId: '' }];
      return [id, { kind: value.kind, spaceId: value.spaceId ?? value.tabId ?? '' }];
    });
    return new Map(entries);
  } catch {
    return new Map();
  }
};

let alerts = new Map<string, TileAlert>();

export const hydrateAlerts = (): void => {
  alerts = load();
  void invoke('set_pending_count', { count: alerts.size }).catch(() => {});
  listeners.forEach((fn) => fn());
};

const commit = (next: Map<string, TileAlert>): void => {
  alerts = next;
  setPref(ALERTS_KEY, JSON.stringify(Object.fromEntries(next)));
  void invoke('set_pending_count', { count: next.size }).catch(() => {});
  listeners.forEach((fn) => fn());
};

export const getAlerts = (): Map<string, TileAlert> => alerts;

export const subscribeAlerts = (fn: () => void): (() => void) => {
  listeners.add(fn);
  return () => listeners.delete(fn);
};

export const setAlert = (tileId: string, kind: NotifyKind, spaceId: string): void => {
  const current = alerts.get(tileId);
  if (current?.kind === kind && current.spaceId === spaceId) return;
  commit(new Map(alerts).set(tileId, { kind, spaceId }));
};

export const clearAlert = (tileId: string): void => {
  if (!alerts.has(tileId)) return;
  const next = new Map(alerts);
  next.delete(tileId);
  commit(next);
};

export const clearTileNotifications = (tileId: string): void => {
  void emit('notif:dismiss', { tileId }).catch(() => {});
  clearAlert(tileId);
};

export const clearSpaceAlerts = (spaceId: string): void => {
  const next = new Map([...alerts].filter(([, alert]) => alert.spaceId !== spaceId));
  if (next.size === alerts.size) return;
  commit(next);
};

export const hasSpaceAlert = (spaceId: string): boolean => {
  for (const alert of alerts.values()) if (alert.spaceId === spaceId) return true;
  return false;
};
