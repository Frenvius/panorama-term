import { homeDir as tauriHomeDir } from '@tauri-apps/api/path';

import { invoke, isRemote } from '~/adapter/transport';
import { SIDECAR_HTTP } from '~/adapter/pty/sidecar.client';

export interface DirEntry {
  name: string;
  path: string;
  dir: boolean;
  ignored?: boolean;
}

export const readDir = (path: string): Promise<DirEntry[]> => {
  const result = invoke<DirEntry[]>('read_dir', { path });
  return isRemote() ? result : result.catch(() => [] as DirEntry[]);
};

export const listFolders = async (path: string): Promise<DirEntry[]> => {
  const entries = await invoke<DirEntry[]>('read_dir', { path });
  return entries.filter((entry) => entry.dir);
};

export interface CwdFileHit {
  path: string;
  dir: boolean;
}

export const searchCwdFiles = async (cwd: string, query: string, limit = 100): Promise<CwdFileHit[]> => {
  const url = `${SIDECAR_HTTP}/files/search?cwd=${encodeURIComponent(cwd)}&q=${encodeURIComponent(query)}&limit=${limit}`;
  const res = await fetch(url);
  if (!res.ok) throw new Error(`files/search: ${res.status}`);
  const data = (await res.json()) as { results?: CwdFileHit[] };
  return data.results ?? [];
};

// A remote client reads the host's files, so it needs the host's home.
export const homeDir = (): Promise<string> => (isRemote() ? invoke<string>('home_dir') : tauriHomeDir()).catch(() => '');

export const readTextFile =(path: string): Promise<string> => invoke<string>('read_text_file', { path });

export const readFileHead = (path: string, maxBytes: number): Promise<string> =>
  invoke<string>('read_file_head', { path, maxBytes });

export const readFileTail = (path: string, maxBytes: number): Promise<string> =>
  invoke<string>('read_file_tail', { path, maxBytes });

export const readFileBytes = (path: string): Promise<ArrayBuffer> => invoke<ArrayBuffer>('read_file_bytes', { path });

export const writeTextFile = (path: string, content: string): Promise<void> =>
  invoke<void>('write_text_file', { path, content });

export const createEntry = (path: string, dir: boolean): Promise<void> => invoke<void>('create_entry', { path, dir });

export const watchFile = (path: string): Promise<number> => invoke<number>('watch_text_file', { path });

export const unwatchFile = (id: number): Promise<void> => invoke<void>('unwatch_text_file', { id });
