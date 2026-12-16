import type { Tile } from '~/domain/interfaces/canvas.interface';
import type { TileStatus } from '~/usecase/util/tileStatus';
import { tileLabel } from '~/usecase/util/title';

export const relativeTime = (at: number, now: number): string => {
  const diff = now - at;
  if (diff < 60_000) return 'now';
  const mins = Math.floor(diff / 60_000);
  if (mins < 60) return `${mins}m`;
  const hours = Math.floor(mins / 60);
  if (hours < 24) return `${hours}h`;
  return `${Math.floor(hours / 24)}d`;
};

const HOME_RE = /^([A-Za-z]:[\\/]Users[\\/][^\\/]+|\/home\/[^\\/]+|\/Users\/[^\\/]+)([\\/]|$)/;

export const shortLocation = (cwd: string): string => {
  const homeMatch = cwd.match(HOME_RE);
  if (homeMatch) {
    const rest = cwd.slice(homeMatch[1].length).replace(/^[\\/]/, '');
    if (!rest) return '~';
    const parts = rest.split(/[\\/]/);
    return parts.length <= 2 ? `~/${parts.join('/')}` : `~/${parts[parts.length - 2]}/${parts[parts.length - 1]}`;
  }
  const parts = cwd.replace(/[\\/]+$/, '').split(/[\\/]/);
  if (parts.length < 2) return cwd;
  return `${parts[parts.length - 2]}/${parts[parts.length - 1]}`;
};

export const stateLabel = (status: TileStatus | null, isDormant: boolean): string | null => {
  if (isDormant) return 'Sleeping';
  if (status === 'waiting') return 'Needs you';
  if (status === 'working') return 'Working';
  return null;
};

const looseName = (text: string): string => text.toLowerCase().replace(/[^a-z0-9]/g, '');

export const folderMatchesTitle = (cwd: string | undefined, title: string | undefined): boolean => {
  if (!cwd || !title) return false;
  const folder = cwd.split(/[\\/]/).filter(Boolean).pop() ?? '';
  return looseName(folder) !== '' && looseName(folder) === looseName(title);
};

export const shortModel = (model: string): string => model.replace(/^claude-/, '');

interface SubtitleParts {
  cwd?: string;
  agent?: string;
  model?: string;
  branch?: string;
  project?: string;
}

export const tileSubtitle = ({ cwd, agent, model, branch, project }: SubtitleParts): string => {
  const parts: string[] = [];
  if (project) parts.push(project);
  if (cwd && !folderMatchesTitle(cwd, project)) parts.push(shortLocation(cwd));
  if (model) parts.push(shortModel(model));
  else if (agent) parts.push(agent);
  if (branch) parts.push(branch);
  return parts.join(' · ');
};

export const matchesTileQuery = (
  tile: Tile,
  needle: string,
  extras: { groupTitle?: string; agent?: string; model?: string }
): boolean => {
  if (!needle) return true;
  const n = needle.toLowerCase();
  if (tileLabel(tile).toLowerCase().includes(n)) return true;
  if (extras.groupTitle?.toLowerCase().includes(n)) return true;
  if (tile.cwd?.toLowerCase().includes(n)) return true;
  if (extras.agent?.toLowerCase().includes(n)) return true;
  if (extras.model?.toLowerCase().includes(n)) return true;
  if (tile.branch?.toLowerCase().includes(n)) return true;
  return false;
};
