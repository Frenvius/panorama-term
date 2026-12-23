export interface FolderCrumb {
  dir: string;
  label: string;
}

const DRIVE_ROOT = /^[A-Za-z]:\/$/;

export const toSlashes = (raw: string): string => raw.replace(/\\/g, '/');

export const isAbsolutePath = (path: string): boolean => /^([A-Za-z]:(\/|$)|~?\/)/.test(path);

export const toFullPath = (root: string, filePath: string): string => {
  if (/^(?:[A-Za-z]:[\\/]|\/)/.test(filePath)) return filePath;
  const normRoot = root.replace(/[\\/]+$/, '');
  const normRel = filePath.replace(/^[\\/]+/, '');
  return normRoot ? `${normRoot}/${normRel}` : filePath;
};

export const asFolder = (path: string): string => (path && !path.endsWith('/') ? `${path}/` : path);

export const cleanPastedPath = (raw: string): string => toSlashes(raw.trim().replace(/^(["'])(.*)\1$/, '$2'));

export const splitQuery = (query: string): { dir: string; needle: string } => {
  const end = query.lastIndexOf('/') + 1;
  return { dir: query.slice(0, end), needle: query.slice(end) };
};

export const folderTarget = (dir: string): string => (dir === '/' || DRIVE_ROOT.test(dir) ? dir : dir.replace(/\/+$/, ''));

export const parentFolder = (dir: string): string => {
  if (dir === '/' || DRIVE_ROOT.test(dir)) return '';
  return splitQuery(folderTarget(dir)).dir;
};

export const folderCrumbs = (dir: string): FolderCrumb[] => {
  const crumbs: FolderCrumb[] = [];
  for (let at = dir; at; at = parentFolder(at)) {
    const target = folderTarget(at);
    crumbs.unshift({ dir: at, label: at === '/' ? '/' : splitQuery(target.replace(/\/$/, '')).needle });
  }
  return [{ dir: '', label: 'Computer' }, ...crumbs];
};
