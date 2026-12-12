import { structuredPatch } from 'diff';

export interface DiffLine {
  kind: '+' | '-' | ' ';
  text: string;
}

export const MAX_DIFF_ROWS = 40;

const NO_NEWLINE_MARKER = '\\ No newline';

const patchLines = (oldStr: string, newStr: string): DiffLine[] => {
  const patch = structuredPatch('', '', oldStr, newStr);
  const lines: DiffLine[] = [];
  for (const hunk of patch.hunks) {
    for (const entry of hunk.lines) {
      if (entry.startsWith(NO_NEWLINE_MARKER)) continue;
      const kind = entry[0] === '+' ? '+' : entry[0] === '-' ? '-' : ' ';
      lines.push({ kind, text: entry.slice(1) });
    }
  }
  return lines;
};

export const computeEditDiff = (oldStr: string, newStr: string): { lines: DiffLine[]; overflow: number } => {
  const all = patchLines(oldStr, newStr);
  const overflow = Math.max(0, all.length - MAX_DIFF_ROWS);
  return { lines: all.slice(0, MAX_DIFF_ROWS), overflow };
};

export const computeWriteDiff = (content: string): { lines: DiffLine[]; overflow: number } => {
  const added: DiffLine[] = content.split('\n').map((t) => ({ kind: '+' as const, text: t }));
  const overflow = Math.max(0, added.length - MAX_DIFF_ROWS);
  return { lines: added.slice(0, MAX_DIFF_ROWS), overflow };
};