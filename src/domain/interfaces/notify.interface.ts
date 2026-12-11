export type NotifyKind = 'finished' | 'attention' | 'permission' | 'idle' | 'generic';

export interface NotifyPayload {
  id: number;
  tileId: string;
  spaceId: string | null;
  kind: NotifyKind;
  title: string;
  text?: string;
  runId?: string;
}

export interface NotifyTarget {
  tileId: string;
  spaceId: string | null;
  runId?: string;
}
