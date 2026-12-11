export interface DiffLine {
  kind: '+' | '-';
  text: string;
}

export const MAX_DIFF_ROWS = 40;

export const computeEditDiff = (oldStr: string, newStr: string): { lines: DiffLine[]; overflow: number } => {
  const removed: DiffLine[] = oldStr.split('\n').map((t) => ({ kind: '-' as const, text: t }));
  const added: DiffLine[] = newStr.split('\n').map((t) => ({ kind: '+' as const, text: t }));
  const all = [...removed, ...added];
  const overflow = Math.max(0, all.length - MAX_DIFF_ROWS);
  return { lines: all.slice(0, MAX_DIFF_ROWS), overflow };
};

export const computeWriteDiff = (content: string): { lines: DiffLine[]; overflow: number } => {
  const added: DiffLine[] = content.split('\n').map((t) => ({ kind: '+' as const, text: t }));
  const overflow = Math.max(0, added.length - MAX_DIFF_ROWS);
  return { lines: added.slice(0, MAX_DIFF_ROWS), overflow };
};
