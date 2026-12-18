export interface SentFile {
  path: string;
  name: string;
  image: boolean;
}

export interface SentFilesView {
  caption: string;
  files: SentFile[];
}

export const SEND_FILE_TOOL = 'SendUserFile';

const IMAGE_EXTENSIONS = ['png', 'jpg', 'jpeg', 'gif', 'webp', 'bmp'];
const ABSOLUTE_PATH = /^([a-zA-Z]:[\\/]|[\\/])/;

export const resolvePath = (raw: string, cwd: string): string => {
  if (ABSOLUTE_PATH.test(raw) || !cwd) return raw;
  const separator = cwd.includes('\\') ? '\\' : '/';
  return `${cwd.replace(/[\\/]+$/, '')}${separator}${raw}`;
};

export const describeFile = (path: string): SentFile => {
  const name = path.split(/[\\/]/).pop() ?? path;
  const extension = name.includes('.') ? name.split('.').pop()!.toLowerCase() : '';
  return { path, name, image: IMAGE_EXTENSIONS.includes(extension) };
};

export const parseSentFiles = (input: unknown, cwd: string): SentFilesView => {
  const source = (input && typeof input === 'object' ? input : {}) as { files?: unknown; caption?: unknown };
  const raws = Array.isArray(source.files) ? source.files.filter((f): f is string => typeof f === 'string') : [];
  const files = raws.map((raw) => describeFile(resolvePath(raw, cwd)));
  return { caption: typeof source.caption === 'string' ? source.caption.trim() : '', files };
};
