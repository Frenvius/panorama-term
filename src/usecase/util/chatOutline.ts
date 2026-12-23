import type { ChatDiffStat } from '~/usecase/util/chatFormat';
import type { TreeFile, TreeNode } from '~/usecase/util/fileTree';
import type { ChatLogRow, ChatCheckpoint } from '~/usecase/converter/chatSession.converter';
import type { ChatFileStat, ChatTodoItem } from '~/domain/interfaces/chatSession.interface';

import { stripImageMarkers } from '~/usecase/util/imageMarkers';
import { editDiff, relativePath } from '~/usecase/util/chatFormat';
import { sortTree, compactTree, buildDirTree } from '~/usecase/util/fileTree';

export interface ChatPromptEntry {
  id: string;
  text: string;
}

export interface ChatFileEntry extends ChatDiffStat {
  path: string;
}

export type ChatTreeFile = ChatFileEntry & TreeFile;

interface FileEdit {
  path: string;
  input: Record<string, unknown>;
}

const asRecord = (value: unknown): Record<string, unknown> => (value && typeof value === 'object' ? (value as Record<string, unknown>) : {});

export const chatPrompts = (rows: ChatLogRow[]): ChatPromptEntry[] =>
  rows.flatMap((row) => (row.kind === 'user' ? [{ id: row.id, text: stripImageMarkers(row.text) ? row.text.trim() : 'Image' }] : []));

export const turnRowsOf = (rows: ChatLogRow[], promptId: string | null): ChatLogRow[] => {
  const start = rows.findIndex((row) => row.id === promptId);
  if (start === -1) return [];
  const length = rows.slice(start + 1).findIndex((row) => row.kind === 'user');
  return length === -1 ? rows.slice(start) : rows.slice(start, start + 1 + length);
};

const fileEditsOf = (value: unknown): FileEdit[] => {
  const input = asRecord(value);
  if (Array.isArray(input.changes)) return input.changes.flatMap((change) => fileEditsOf({ ...asRecord(change), changes: undefined }));
  const path = input.file_path ?? input.notebook_path ?? input.path;
  return typeof path === 'string' && path ? [{ path, input }] : [];
};

const turnFiles = (turnRows: ChatLogRow[]): ChatFileEntry[] =>
  turnRows.flatMap((row) => {
    if (row.kind !== 'tool' || row.toolKind !== 'file_edit' || row.status !== 'ok') return [];
    return fileEditsOf(row.input).map(({ path, input }) => ({ ...editDiff(input), path }));
  });

export const splitTurns = (rows: ChatLogRow[]): ChatLogRow[][] => {
  const turns: ChatLogRow[][] = [];
  for (const row of rows) {
    if (row.kind === 'user' || turns.length === 0) turns.push([]);
    turns[turns.length - 1].push(row);
  }
  return turns;
};

export const turnCheckpoint = (turnRows: ChatLogRow[]): ChatCheckpoint | null => {
  if (!turnRows.some((row) => row.kind === 'tool')) return null;
  const end = turnRows.find((row) => row.kind === 'turn' && row.checkpoint !== null && row.checkpoint.files > 0);
  return end?.kind === 'turn' ? end.checkpoint : null;
};

const pathKey = (path: string): string => path.replace(/\\/g, '/').toLowerCase();

const isSameFile = (a: string, b: string): boolean => a === b || a.endsWith(`/${b}`) || b.endsWith(`/${a}`);

const mergeTurn = (edited: ChatFileEntry[], stats: ChatFileStat[]): ChatFileEntry[] => {
  const keys = edited.map((file) => pathKey(file.path));
  const covered = new Set<number>();
  const changed = stats.map((stat): ChatFileEntry => {
    const repoKey = pathKey(stat.path);
    keys.forEach((key, index) => {
      if (isSameFile(key, repoKey)) covered.add(index);
    });
    return stat;
  });
  return [...changed, ...edited.filter((_, index) => !covered.has(index))];
};

export const chatFiles = (rows: ChatLogRow[], statsByTurn: Map<number, ChatFileStat[]>, cwd: string): ChatFileEntry[] => {
  const files = new Map<string, ChatFileEntry>();
  for (const turnRows of splitTurns(rows)) {
    const checkpoint = turnCheckpoint(turnRows);
    const stats = (checkpoint && statsByTurn.get(checkpoint.turn)) ?? [];
    for (const entry of mergeTurn(turnFiles(turnRows), stats)) {
      const path = relativePath(entry.path, cwd);
      const key = pathKey(path);
      const known = files.get(key);
      files.delete(key);
      files.set(key, {
        path,
        added: entry.added + (known?.added ?? 0),
        removed: entry.removed + (known?.removed ?? 0)
      });
    }
  }
  return [...files.values()].reverse();
};

export const filesDiffStat = (files: ChatFileEntry[]): ChatDiffStat => ({
  added: files.reduce((sum, file) => sum + file.added, 0),
  removed: files.reduce((sum, file) => sum + file.removed, 0)
});

export const toTreeFile = (file: ChatFileEntry): ChatTreeFile => {
  const path = file.path.replace(/\\/g, '/');
  const slash = path.lastIndexOf('/');
  return { ...file, name: path.slice(slash + 1), dir: path.slice(0, Math.max(slash, 0)) };
};

export const chatFileTree = (files: ChatTreeFile[]): TreeNode<ChatTreeFile>[] => compactTree(sortTree(buildDirTree(files, 'chat')));

export const turnTodos = (turnRows: ChatLogRow[]): ChatTodoItem[] => turnRows.flatMap((row) => (row.kind === 'todo' ? row.items : []));
