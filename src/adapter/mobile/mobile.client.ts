import type { MobileState, MobilePairing } from '~/domain/interfaces/mobile.interface';

import { LOCAL_SIDECAR_HTTP } from '~/adapter/pty/sidecar.client';

const request = async <T>(path: string, method = 'GET'): Promise<T> => {
  const response = await fetch(`${LOCAL_SIDECAR_HTTP}/mobile/${path}`, { method });
  if (!response.ok) {
    const body = (await response.json().catch(() => null)) as { error?: string } | null;
    throw new Error(body?.error ?? `mobile ${path} failed: ${response.status}`);
  }
  return (await response.json()) as T;
};

export const fetchMobileState = (): Promise<MobileState> => request<MobileState>('state');

export const fetchTileActivity = (): Promise<Record<string, number>> => request<Record<string, number>>('activity');

export const startMobilePairing = (desktop = false): Promise<MobilePairing> =>
  request<MobilePairing>(`pair${desktop ? '?desktop=1' : ''}`, 'POST');

export const cancelMobilePairing = (): Promise<MobileState> => request<MobileState>('cancel', 'POST');

export const setMobileEnabled = (on: boolean): Promise<MobileState> =>
  request<MobileState>(`enable?on=${on ? 1 : 0}`, 'POST');

export const setMobileRemote = (on: boolean): Promise<MobileState> =>
  request<MobileState>(`remote?on=${on ? 1 : 0}`, 'POST');

export const setMobilePort = (value: string): Promise<MobileState> =>
  request<MobileState>(`port?value=${encodeURIComponent(value)}`, 'POST');

export const revokeMobileDevice = (id: string): Promise<MobileState> =>
  request<MobileState>(`revoke?id=${encodeURIComponent(id)}`, 'POST');
