import type { FolderRowItem } from '~/usecase/util/folderPicker';

import React from 'react';

import { homeDir } from '~/adapter/fs/fs.client';
import { isRemote } from '~/adapter/transport';
import { useFolderListing } from '~/usecase/hooks/useFolderListing';
import { completionFor, buildFolderSections } from '~/usecase/util/folderPicker';
import { DEFAULT_PROJECT, normalizeProjectPath } from '~/usecase/util/projectLayout';
import { asFolder, toSlashes, splitQuery, folderTarget, parentFolder } from '~/usecase/util/folderPath';

interface FolderPickerOptions {
  recentProjects: string[];
  existingProjects: string[];
  initialPath?: string | null;
}

const NONE = -1;

const pathKey = (path: string): string => normalizeProjectPath(path).toLowerCase();

const isRealPath = (path?: string | null): path is string => Boolean(path?.trim()) && path !== DEFAULT_PROJECT;

const startQueryFor = (initialPath: string | null | undefined, recentProjects: string[]): string | null => {
  const anchor = [initialPath, ...recentProjects].find(isRealPath);
  return anchor ? parentFolder(asFolder(toSlashes(anchor.trim()))) : null;
};

const pickableRecents = (recentProjects: string[], excluded: Set<string>): string[] => {
  const byKey = new Map(recentProjects.filter(isRealPath).map((path) => [pathKey(path), normalizeProjectPath(path)]));
  return [...byKey].filter(([key]) => !excluded.has(key)).map(([, path]) => path);
};

export const useFolderPicker = ({ initialPath, recentProjects, existingProjects }: FolderPickerOptions) => {
  const existing = React.useMemo(() => new Set(existingProjects.map(pathKey)), [existingProjects]);
  const currentKey = isRealPath(initialPath) ? pathKey(initialPath) : null;
  const recents = React.useMemo(
    () => pickableRecents(recentProjects, new Set(currentKey ? [...existing, currentKey] : existing)),
    [existing, currentKey, recentProjects]
  );

  const [home, setHome] = React.useState('');
  const [startQuery] = React.useState(() => startQueryFor(initialPath, recentProjects));
  const [query, setQuery] = React.useState(startQuery ?? '');
  const [cursor, setCursor] = React.useState(recents.length ? 0 : NONE);

  React.useEffect(() => {
    if (isRemote()) return;
    let alive = true;
    void homeDir().then((path) => {
      if (!alive || !path) return;
      const folder = asFolder(toSlashes(path));
      setHome(folder);
      if (startQuery === null) setQuery((typed) => typed || folder);
    });
    return () => {
      alive = false;
    };
  }, [startQuery]);

  const { dir, needle } = splitQuery(query);
  const { status, folders } = useFolderListing(dir);

  const recentsVisible = Boolean(needle) || !query || query === startQuery;
  const sections = React.useMemo(
    () => buildFolderSections({ needle, folders, recents: recentsVisible ? recents : [] }),
    [needle, folders, recents, recentsVisible]
  );
  const rows = React.useMemo(() => sections.flatMap((section) => section.rows), [sections]);

  const at = Math.min(needle ? Math.max(cursor, 0) : cursor, rows.length - 1);
  const active: FolderRowItem | null = rows[at] ?? null;
  const settled = status !== 'loading' || !needle;
  const openedFolder = !needle && status === 'ready' && dir ? folderTarget(dir) : null;

  const changeQuery = (raw: string) => {
    const next = toSlashes(raw);
    setQuery(home && next.startsWith('~/') ? home + next.slice(2) : next);
    setCursor(NONE);
  };

  const openFolder = (path: string) => changeQuery(asFolder(path));

  const openParent = () => changeQuery(needle ? dir : parentFolder(dir));

  const moveCursor = (delta: 1 | -1) => {
    const first = needle ? 0 : NONE;
    const next = at + delta;
    setCursor(next < first ? rows.length - 1 : next >= rows.length ? first : next);
  };

  return {
    at,
    dir,
    rows,
    query,
    active,
    needle,
    status,
    sections,
    openFolder,
    openParent,
    moveCursor,
    changeQuery,
    completion: completionFor(active, needle),
    target: settled ? (active?.path ?? openedFolder) : null,
    isExisting: (path: string): boolean => existing.has(pathKey(path)),
    isCurrent: (path: string): boolean => pathKey(path) === currentKey
  };
};
