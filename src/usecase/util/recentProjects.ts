import { getPref, setPref } from '~/usecase/util/prefs';
import { DEFAULT_PROJECT, normalizeProjectPath } from '~/usecase/util/projectLayout';

const RECENT_KEY = 'panorama:recentProjects';
const RECENT_MAX = 12;

type MaybePath = string | undefined | null;

interface RecentProjectsInput {
  known?: MaybePath[];
  opened?: MaybePath[];
  recent: string[];
}

export const mergeRecentProjects = ({ known = [], opened = [], recent }: RecentProjectsInput): string[] => {
  const byKey = new Map<string, string>();
  for (const raw of [...opened, ...recent, ...known]) {
    const path = normalizeProjectPath(raw ?? '');
    if (!path || path === DEFAULT_PROJECT || byKey.has(path.toLowerCase())) continue;
    byKey.set(path.toLowerCase(), path);
  }
  return [...byKey.values()].slice(0, RECENT_MAX);
};

export const loadRecentProjects = (): string[] => {
  try {
    const raw: unknown = JSON.parse(getPref(RECENT_KEY) || '[]');
    if (!Array.isArray(raw)) return [];
    return mergeRecentProjects({ recent: raw.filter((item): item is string => typeof item === 'string') });
  } catch {
    return [];
  }
};

export const saveRecentProjects = (projects: string[]): void => setPref(RECENT_KEY, JSON.stringify(projects));
