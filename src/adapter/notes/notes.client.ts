import { invoke } from '~/adapter/transport';

export const readNote = (noteId: string): Promise<string | null> =>
  invoke('read_note', { noteId });

export const writeNote = (noteId: string, content: string): Promise<void> =>
  invoke('write_note', { noteId, content });

export const deleteNote = (noteId: string): Promise<void> =>
  invoke('delete_note', { noteId });

export const linkNote = (noteId: string, termTileId: string, title: string): Promise<string> =>
  invoke('link_note', { noteId, termTileId, title });

export const unlinkNote = (noteId: string, termTileId: string): Promise<void> =>
  invoke('unlink_note', { noteId, termTileId });

export const linkTerm = (aId: string, aName: string, bId: string, bName: string): Promise<void> =>
  invoke('link_term', { aId, aName, bId, bName });

export const unlinkTerm = (aId: string, bId: string): Promise<void> =>
  invoke('unlink_term', { aId, bId });
