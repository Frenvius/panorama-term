import type { DirEntry } from '~/adapter/fs/fs.client';

import { fuzzyMatch } from '~/usecase/util/fuzzy';
import { toSlashes } from '~/usecase/util/folderPath';
import { projectName } from '~/usecase/util/projectLayout';

export type FolderRowKind = 'recent' | 'folder';

export interface FolderRowItem {
  path: string;
  name: string;
  hits: number[];
  score: number;
  muted: boolean;
  kind: FolderRowKind;
}

export interface FolderSection {
  hidden: number;
  kind: FolderRowKind;
  rows: FolderRowItem[];
}

interface FolderSectionsInput {
  needle: string;
  recents: string[];
  folders: DirEntry[];
}

const RECENT_CAP = 5;
const FOLDER_CAP = 200;

const range = (from: number, length: number): number[] => Array.from({ length }, (_, i) => from + i);

const matchName = (name: string, needle: string): { score: number; hits: number[] } | null => {
  if (!needle) return { score: 0, hits: [] };
  const at = name.toLowerCase().indexOf(needle.toLowerCase());
  if (at >= 0) {
    const score = at > 0 ? 2 : name.length === needle.length ? 4 : 3;
    return { score, hits: range(at, needle.length) };
  }
  const hits = fuzzyMatch(needle, name);
  return hits && { score: 1, hits };
};

const matchRecent = (path: string, name: string, needle: string): { score: number; hits: number[] } | null =>
  matchName(name, needle) ?? (path.toLowerCase().includes(needle.toLowerCase()) ? { score: 1, hits: [] } : null);

const recentRow = (path: string, needle: string): FolderRowItem | null => {
  const name = projectName(path);
  const match = matchRecent(path, name, needle);
  return match && { ...match, path, name, muted: false, kind: 'recent' };
};

const folderRow = (entry: DirEntry, needle: string): FolderRowItem | null => {
  const match = matchName(entry.name, needle);
  const muted = entry.name.startsWith('.') || Boolean(entry.ignored);
  return match && { ...match, path: toSlashes(entry.path), name: entry.name, muted, kind: 'folder' };
};

const isRow = (row: FolderRowItem | null): row is FolderRowItem => row !== null;

const byRelevance = (a: FolderRowItem, b: FolderRowItem): number => b.score - a.score || Number(a.muted) - Number(b.muted);

const topScore = (section: FolderSection): number => section.rows[0]?.score ?? 0;

export const buildFolderSections = ({ needle, recents, folders }: FolderSectionsInput): FolderSection[] => {
  const folderRows = folders.map((entry) => folderRow(entry, needle)).filter(isRow).sort(byRelevance);
  const listed = new Set(needle ? folderRows.map((row) => row.path.toLowerCase()) : []);
  const recentRows = recents
    .map((path) => recentRow(path, needle))
    .filter(isRow)
    .filter((row) => !listed.has(row.path.toLowerCase()))
    .sort(byRelevance);

  const recent: FolderSection = { kind: 'recent', hidden: 0, rows: recentRows.slice(0, RECENT_CAP) };
  const folder: FolderSection = {
    kind: 'folder',
    rows: folderRows.slice(0, FOLDER_CAP),
    hidden: Math.max(folderRows.length - FOLDER_CAP, 0)
  };
  const recentFirst = !needle || topScore(recent) > topScore(folder);
  return (recentFirst ? [recent, folder] : [folder, recent]).filter((section) => section.rows.length > 0);
};

export const completionFor = (row: FolderRowItem | null, needle: string): string => {
  if (row?.kind !== 'folder' || !row.name.toLowerCase().startsWith(needle.toLowerCase())) return '';
  return row.name.slice(needle.length);
};
