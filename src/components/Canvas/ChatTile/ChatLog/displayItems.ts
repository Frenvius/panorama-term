import type { ChatLogRow } from '~/usecase/converter/chatSession.converter';

import { SEND_FILE_TOOL } from '~/usecase/util/sentFiles';
import { stoppedLabel, formatDuration, buildGroupSummary, isCollapsibleToolKind } from '~/usecase/util/chatFormat';

export type DisplayItem =
  | { kind: 'row'; row: ChatLogRow; at?: number | null }
  | { kind: 'group'; id: string; rows: ChatLogRow[]; summary: string; active: boolean; failed: number }
  | { kind: 'work'; id: string; rows: ChatLogRow[]; label: string; open: boolean }
  | { kind: 'working'; id: string; startedAt: number | null };

type ToolRow = Extract<ChatLogRow, { kind: 'tool' }>;
type TurnEndRow = Extract<ChatLogRow, { kind: 'turn' | 'interrupted' }>;

const isEmptyReasoning = (row: ChatLogRow) => row.kind === 'reasoning' && !row.text?.trim();

const toolRowsOf = (rows: ChatLogRow[]): ToolRow[] => rows.flatMap((row) => (row.kind === 'tool' ? [row] : []));

const isGroupMember = (row: ChatLogRow) =>
  (row.kind === 'tool' && isCollapsibleToolKind(row.toolKind)) ||
  (row.kind === 'permission' && row.decision !== null) ||
  row.kind === 'reasoning';

export const buildDisplayItems = (rows: ChatLogRow[]): DisplayItem[] => {
  const items: DisplayItem[] = [];
  let groupBuf: ChatLogRow[] = [];

  const flushGroup = () => {
    const tools = toolRowsOf(groupBuf);
    if (tools.length === 0) {
      for (const row of groupBuf) items.push({ kind: 'row', row });
    } else {
      const active = tools.some((tool) => tool.status === 'running');
      items.push({
        active,
        kind: 'group',
        rows: groupBuf,
        id: groupBuf[0].id,
        failed: tools.filter((tool) => tool.status === 'error').length,
        summary: buildGroupSummary(tools.map((tool) => tool.toolKind), active)
      });
    }
    groupBuf = [];
  };

  for (const row of rows) {
    if (isEmptyReasoning(row)) continue;
    if (isGroupMember(row)) {
      groupBuf.push(row);
    } else {
      flushGroup();
      items.push({ kind: 'row', row });
    }
  }
  flushGroup();
  return items;
};

const isAlwaysVisible = (row: ChatLogRow) => {
  switch (row.kind) {
    case 'user':
    case 'error':
    case 'plan':
    case 'compacted':
    case 'interrupted':
      return true;
    case 'permission':
      return row.decision === null;
    case 'question':
      return !row.resolved;
    case 'tool':
      return row.title === SEND_FILE_TOOL;
    default:
      return false;
  }
};

const isAnswerBoundary = (row: ChatLogRow) => row.kind !== 'assistant' && row.kind !== 'turn' && !isAlwaysVisible(row);

const workLabel = (work: ChatLogRow[], end: TurnEndRow | undefined): string => {
  if (end?.kind === 'interrupted') return stoppedLabel(end);
  if (end?.startedAt != null && end.completedAt != null) return `Worked for ${formatDuration(end.completedAt - end.startedAt)}`;
  const tools = toolRowsOf(work);
  if (tools.length === 0) return 'Details';
  return buildGroupSummary(tools.map((tool) => tool.toolKind), false);
};

const splitTurns = (rows: ChatLogRow[]): ChatLogRow[][] => {
  const turns: ChatLogRow[][] = [];
  for (const row of rows) {
    if (row.kind === 'user' || turns.length === 0) turns.push([]);
    turns[turns.length - 1].push(row);
  }
  return turns;
};

const buildOpenTurnItems = (turnRows: ChatLogRow[]): DisplayItem[] => {
  const rows = turnRows.filter((row) => row.kind !== 'turn');
  const [head, ...rest] = rows;
  if (head?.kind !== 'user') return buildDisplayItems(rows);
  return [{ kind: 'row', row: head, at: head.at }, ...buildDisplayItems(rest)];
};

const isTurnEnd = (row: ChatLogRow): row is TurnEndRow => row.kind === 'turn' || row.kind === 'interrupted';

const turnEndOf = (turnRows: ChatLogRow[]): TurnEndRow | undefined => [...turnRows].reverse().find(isTurnEnd);

const liveTurnStart = (turnRows: ChatLogRow[] | undefined): number | null => {
  const head = turnRows?.[0];
  return turnRows && head?.kind === 'user' && !turnRows.some(isTurnEnd) ? head.at : null;
};

const buildEndedTurnItems = (turnRows: ChatLogRow[], end: TurnEndRow | undefined, expandedIds: ReadonlySet<string>): DisplayItem[] => {
  const rows = turnRows.filter((row) => !isEmptyReasoning(row));
  let answerStart = rows.length;
  while (answerStart > 0 && !isAnswerBoundary(rows[answerStart - 1])) answerStart--;

  const lastAnswer = [...rows].reverse().find((row) => row.kind === 'assistant');
  const stopped = end?.kind === 'interrupted';
  const isAnswer = (row: ChatLogRow, index: number) => row.kind === 'assistant' && (index >= answerStart || (stopped && row === lastAnswer));

  const work: ChatLogRow[] = [];
  const visible: ChatLogRow[] = [];
  rows.forEach((row, index) => {
    if (row.kind === 'turn') return;
    if (isAlwaysVisible(row) || isAnswer(row, index)) visible.push(row);
    else work.push(row);
  });

  const toRowItem = (row: ChatLogRow): DisplayItem => {
    if (row.kind === 'user') return { kind: 'row', row, at: row.at };
    if (row === lastAnswer && end !== undefined) return { kind: 'row', row, at: end.completedAt };
    return { kind: 'row', row };
  };
  if (work.length === 0) return visible.map(toRowItem);

  const id = `w${work[0].id}`;
  const open = expandedIds.has(id);
  const items = open
    ? buildOpenTurnItems(rows.filter((row) => row !== end)).map((item) => (item.kind === 'row' ? toRowItem(item.row) : item))
    : visible.filter((row) => row !== end).map(toRowItem);
  return [...items, { kind: 'work', id, open, rows: work, label: workLabel(work, end) }];
};

// A stopped turn stays open until the next message, so the user can see where the agent was.
const staysOpen = (end: TurnEndRow | undefined, running: boolean): boolean => (end === undefined ? running : end.kind === 'interrupted');

export const buildChatDisplayItems = (rows: ChatLogRow[], running: boolean, expandedIds: ReadonlySet<string>): DisplayItem[] => {
  const turns = splitTurns(rows);
  const items = turns.flatMap((turnRows, index) => {
    const end = turnEndOf(turnRows);
    const latest = index === turns.length - 1;
    return latest && staysOpen(end, running) ? buildOpenTurnItems(turnRows) : buildEndedTurnItems(turnRows, end, expandedIds);
  });
  if (running) items.push({ kind: 'working', id: 'working', startedAt: liveTurnStart(turns[turns.length - 1]) });
  return items;
};
