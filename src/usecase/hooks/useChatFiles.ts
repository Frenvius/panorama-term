import type { ChatFileEntry } from '~/usecase/util/chatOutline';
import type { ChatFileStat } from '~/domain/interfaces/chatSession.interface';
import type { ChatLogRow } from '~/usecase/converter/chatSession.converter';

import React from 'react';

import { getChatTurnFiles } from '~/adapter/chatSession/chatSession.client';
import { chatFiles, splitTurns, turnCheckpoint } from '~/usecase/util/chatOutline';

const RETRY_DELAY_MS = 10_000;

const NO_STATS = new Map<number, ChatFileStat[]>();

interface TurnStats {
  key: string;
  files: ChatFileStat[];
}

interface SessionStats {
  sessionId: string | null;
  byTurn: Map<number, ChatFileStat[]>;
}

const affectsFiles = (row: ChatLogRow) => row.kind === 'user' || row.kind === 'tool' || row.kind === 'turn';

// Streamed text replaces the rows on every token; the file list only depends on these.
const useFileRows = (rows: ChatLogRow[]): ChatLogRow[] => {
  const stable = React.useRef<ChatLogRow[]>([]);
  const next = React.useMemo(() => rows.filter(affectsFiles), [rows]);
  const same = next.length === stable.current.length && next.every((row, index) => row === stable.current[index]);
  if (!same) stable.current = next;
  return stable.current;
};

const checkpointKeys = (rows: ChatLogRow[]): string =>
  splitTurns(rows)
    .flatMap((turnRows) => {
      const checkpoint = turnCheckpoint(turnRows);
      return checkpoint ? [[checkpoint.turn, checkpoint.files, checkpoint.added, checkpoint.removed].join(':')] : [];
    })
    .join(',');

export const useChatFiles = (sessionId: string | null, rows: ChatLogRow[], cwd: string): ChatFileEntry[] => {
  const fileRows = useFileRows(rows);
  const loaded = React.useRef({ sessionId, turns: new Map<number, TurnStats>() });
  const [stats, setStats] = React.useState<SessionStats>({ sessionId, byTurn: NO_STATS });
  const statsByTurn = stats.sessionId === sessionId ? stats.byTurn : NO_STATS;
  const [attempt, setAttempt] = React.useState(0);
  const keys = React.useMemo(() => checkpointKeys(fileRows), [fileRows]);

  React.useEffect(() => {
    if (loaded.current.sessionId !== sessionId) loaded.current = { sessionId, turns: new Map() };
    if (sessionId === null || keys === '') return;
    const known = loaded.current.turns;
    const wanted = keys
      .split(',')
      .map((key) => ({ key, turn: Number.parseInt(key, 10) }))
      .filter(({ key, turn }) => known.get(turn)?.key !== key);
    if (wanted.length === 0) return;
    let stale = false;
    let retryTimer: number | undefined;
    getChatTurnFiles(sessionId, wanted.map(({ turn }) => turn))
      .then((turns) => {
        if (stale) return;
        const filesByTurn = new Map(turns.map(({ turn, files }): [number, ChatFileStat[]] => [turn, files]));
        for (const { key, turn } of wanted) known.set(turn, { key, files: filesByTurn.get(turn) ?? [] });
        setStats({ sessionId, byTurn: new Map([...known].map(([turn, { files }]): [number, ChatFileStat[]] => [turn, files])) });
      })
      .catch((error: unknown) => {
        console.warn('chat files failed', error);
        if (!stale) retryTimer = window.setTimeout(() => setAttempt((current) => current + 1), RETRY_DELAY_MS);
      });
    return () => {
      stale = true;
      window.clearTimeout(retryTimer);
    };
  }, [sessionId, keys, attempt]);

  return React.useMemo(() => chatFiles(fileRows, statsByTurn, cwd), [fileRows, statsByTurn, cwd]);
};
