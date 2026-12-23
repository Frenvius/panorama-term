import type { ChatLogRow } from '~/usecase/converter/chatSession.converter';

import { SEND_FILE_TOOL } from '~/usecase/util/sentFiles';
import { buildGroupSummary, formatDuration, isCollapsibleToolKind } from '~/usecase/util/chatFormat';

export type DisplayItem =
  | { kind: 'row'; row: ChatLogRow; at?: number | null }
  | { kind: 'group'; id: string; rows: ChatLogRow[]; summary: string; active: boolean; failed: number }
  | { kind: 'work'; id: string; rows: ChatLogRow[]; label: string }
  | { kind: 'working'; id: string; startedAt: number | null };

type ToolRow = Extract<ChatLogRow, { kind: 'tool' }>;
type TurnRow = Extract<ChatLogRow, { kind: 'turn' }>;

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

const workLabel = (work: ChatLogRow[], turn: TurnRow | undefined): string => {
  if (turn?.startedAt != null && turn.completedAt != null) return `Worked for ${formatDuration(turn.completedAt - turn.startedAt)}`;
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

const buildLiveTurnItems = (rows: ChatLogRow[]): DisplayItem[] => {
  const [head, ...rest] = rows;
  if (head?.kind !== 'user') return buildDisplayItems(rows);
  return [{ kind: 'row', row: head, at: head.at }, ...buildDisplayItems(rest)];
};

const hasEnded = (turnRows: ChatLogRow[]) => turnRows.some((row) => row.kind === 'turn' || row.kind === 'interrupted');

const liveTurnStart = (turnRows: ChatLogRow[] | undefined): number | null => {
  const head = turnRows?.[0];
  return turnRows && head?.kind === 'user' && !hasEnded(turnRows) ? head.at : null;
};

const buildTurnItems = (turnRows: ChatLogRow[], running: boolean): DisplayItem[] => {
  if (running && !hasEnded(turnRows)) return buildLiveTurnItems(turnRows);
  const rows = turnRows.filter((row) => !isEmptyReasoning(row));
  let answerStart = rows.length;
  while (answerStart > 0 && !isAnswerBoundary(rows[answerStart - 1])) answerStart--;

  const work: ChatLogRow[] = [];
  const visible: ChatLogRow[] = [];
  rows.forEach((row, index) => {
    if (row.kind === 'turn') return;
    if (isAlwaysVisible(row) || (row.kind === 'assistant' && index >= answerStart)) visible.push(row);
    else work.push(row);
  });

  const turn = rows.find((row): row is TurnRow => row.kind === 'turn');
  const lastAnswer = [...visible].reverse().find((row) => row.kind === 'assistant');
  const items: DisplayItem[] = visible.map((row) => {
    if (row.kind === 'user') return { kind: 'row', row, at: row.at };
    if (row === lastAnswer && turn !== undefined) return { kind: 'row', row, at: turn.completedAt };
    return { kind: 'row', row };
  });
  if (work.length > 0) items.push({ kind: 'work', id: `w${work[0].id}`, rows: work, label: workLabel(work, turn) });
  return items;
};

export const buildChatDisplayItems = (rows: ChatLogRow[], running: boolean): DisplayItem[] => {
  const turns = splitTurns(rows);
  const items = turns.flatMap((turnRows, index) => buildTurnItems(turnRows, running && index === turns.length - 1));
  if (running) items.push({ kind: 'working', id: 'working', startedAt: liveTurnStart(turns[turns.length - 1]) });
  return items;
};
