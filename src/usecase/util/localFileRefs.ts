import type { SentFile } from '~/usecase/util/sentFiles';

import { describeFile, resolvePath } from '~/usecase/util/sentFiles';

const DRIVE_PATH = /^[a-zA-Z]:[\\/]/;
const SCHEME = /^[a-zA-Z][a-zA-Z0-9+.-]*:/;
const FILE_URL = /^file:\/\//i;

const decodeSafe = (raw: string): string => {
  try {
    return decodeURIComponent(raw);
  } catch {
    return raw;
  }
};

const fileUrlPath = (target: string): string => {
  const rest = target.replace(FILE_URL, '').replace(/^localhost(?=\/)/i, '');
  const decoded = decodeSafe(rest.split(/[?#]/)[0]);
  return /^\/[a-zA-Z]:/.test(decoded) ? decoded.slice(1) : decoded;
};

export const resolveLocalTarget = (target: string, cwd: string, imageSyntax: boolean): SentFile | null => {
  if (!target || target.startsWith('#')) return null;
  if (FILE_URL.test(target)) return describeFile(fileUrlPath(target));
  if (DRIVE_PATH.test(target) || target.startsWith('/')) return describeFile(target);
  if (!imageSyntax || SCHEME.test(target)) return null;
  return describeFile(resolvePath(target, cwd));
};
