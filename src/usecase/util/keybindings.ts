import { IS_MAC } from '~/usecase/util/platform';
import { getSetting, setSetting } from '~/adapter/settings/settings.client';

export type CommandId =
  | 'tile.fullscreen'
  | 'tile.new'
  | 'note.new'
  | 'tile.close'
  | 'tile.reopen'
  | 'tile.focus'
  | 'canvas.reorder'
  | 'canvas.cluster'
  | 'canvas.undo'
  | 'canvas.redo'
  | 'canvas.redoAlt'
  | 'editor.save'
  | 'editor.find'
  | 'editor.preview'
  | 'view.resetZoom'
  | 'view.navigator'
  | 'view.palette'
  | 'view.home'
  | 'view.toggleMode'
  | 'view.inspector'
  | 'view.resetPanels'
  | 'panel.splitRight'
  | 'panel.splitDown'
  | 'diff.close'
  | 'diff.prevChunk'
  | 'diff.nextChunk'
  | 'diff.prevFile'
  | 'diff.nextFile'
  | 'diff.editFile'
  | 'orch.toggleMode'
  | 'orch.boards'
  | 'projects.tidy'
  | 'chat.new'
  | 'chat.open'
  | 'chat.rowPrev'
  | 'chat.rowNext'
  | 'chat.expand'
  | 'chat.copy'
  | 'chat.composer'
  | 'chat.allow'
  | 'chat.allowSession'
  | 'chat.deny'
  | 'chat.revert'
  | 'chat.fork'
  | 'chat.find'
  | 'chat.interrupt'
  | 'chat.steer'
  | 'chat.scrollBottom'
  | 'prompt.hide'
  | 'prompt.tab';

interface Command {
  id: CommandId;
  label: string;
  group: string;
  defaultCombo: string;
}

const BINDINGS_KEY = 'keybindings';

export const KEYBINDINGS: Command[] = [
  { id: 'tile.new', label: 'New terminal', group: 'Canvas', defaultCombo: 'mod+shift+c' },
  { id: 'note.new', label: 'New note', group: 'Canvas', defaultCombo: 'mod+shift+n' },
  { id: 'tile.close', label: 'Close active tile', group: 'Canvas', defaultCombo: 'mod+w' },
  { id: 'tile.reopen', label: 'Reopen closed tile', group: 'Canvas', defaultCombo: 'mod+shift+t' },
  { id: 'tile.fullscreen', label: 'Toggle fullscreen', group: 'Canvas', defaultCombo: 'mod+shift+f' },
  { id: 'tile.focus', label: 'Focus active tile', group: 'Canvas', defaultCombo: 'alt+f' },
  { id: 'canvas.reorder', label: 'Reorder canvas', group: 'Canvas', defaultCombo: '' },
  { id: 'canvas.cluster', label: 'Cluster canvas at center', group: 'Canvas', defaultCombo: '' },
  { id: 'canvas.undo', label: 'Undo layout change', group: 'Canvas', defaultCombo: 'mod+z' },
  { id: 'canvas.redo', label: 'Redo layout change', group: 'Canvas', defaultCombo: 'mod+shift+z' },
  { id: 'canvas.redoAlt', label: 'Redo layout change (alternate)', group: 'Canvas', defaultCombo: 'mod+y' },
  { id: 'editor.save', label: 'Save file', group: 'Editor', defaultCombo: 'mod+s' },
  { id: 'editor.find', label: 'Find in file', group: 'Editor', defaultCombo: 'mod+f' },
  { id: 'editor.preview', label: 'Toggle Markdown preview', group: 'Editor', defaultCombo: 'mod+shift+v' },
  { id: 'view.resetZoom', label: 'Reset zoom', group: 'View', defaultCombo: 'mod+0' },
  { id: 'view.navigator', label: 'Toggle left sidebar', group: 'View', defaultCombo: 'mod+b' },
  { id: 'view.palette', label: 'Command bar', group: 'View', defaultCombo: 'shift shift' },
  { id: 'view.toggleMode', label: 'Switch space mode', group: 'View', defaultCombo: 'mod+shift+m' },
  { id: 'panel.splitRight', label: 'Split panel right', group: 'Focus', defaultCombo: 'mod+\\' },
  { id: 'panel.splitDown', label: 'Split panel down', group: 'Focus', defaultCombo: 'mod+shift+\\' },
  { id: 'view.home', label: 'Go to home', group: 'Focus', defaultCombo: 'alt+home' },
  { id: 'view.inspector', label: 'Toggle right sidebar', group: 'Focus', defaultCombo: 'mod+alt+b' },
  { id: 'view.resetPanels', label: 'Reset panel layout', group: 'View', defaultCombo: '' },
  { id: 'diff.close', label: 'Close viewer', group: 'Diff viewer', defaultCombo: 'escape' },
  { id: 'diff.prevChunk', label: 'Previous difference', group: 'Diff viewer', defaultCombo: 'alt+arrowup' },
  { id: 'diff.nextChunk', label: 'Next difference', group: 'Diff viewer', defaultCombo: 'alt+arrowdown' },
  { id: 'diff.prevFile', label: 'Previous file', group: 'Diff viewer', defaultCombo: 'alt+arrowleft' },
  { id: 'diff.nextFile', label: 'Next file', group: 'Diff viewer', defaultCombo: 'alt+arrowright' },
  { id: 'diff.editFile', label: 'Edit file', group: 'Diff viewer', defaultCombo: 'f4' },
  { id: 'orch.toggleMode', label: 'Toggle orchestrate mode', group: 'Canvas', defaultCombo: 'mod+shift+o' },
  { id: 'orch.boards', label: 'Open boards', group: 'Canvas', defaultCombo: 'mod+shift+b' },
  { id: 'projects.tidy', label: 'Tidy projects with AI', group: 'Canvas', defaultCombo: 'mod+alt+t' },
  { id: 'chat.new', label: 'New chat session', group: 'Canvas', defaultCombo: 'mod+t' },
  { id: 'chat.open', label: 'Open past session', group: 'Canvas', defaultCombo: 'mod+shift+h' },
  { id: 'chat.rowPrev', label: 'Chat: select previous row', group: 'Chat tile', defaultCombo: '' },
  { id: 'chat.rowNext', label: 'Chat: select next row', group: 'Chat tile', defaultCombo: '' },
  { id: 'chat.expand', label: 'Chat: toggle row expand', group: 'Chat tile', defaultCombo: '' },
  { id: 'chat.copy', label: 'Chat: copy selected row', group: 'Chat tile', defaultCombo: '' },
  { id: 'chat.composer', label: 'Chat: focus composer', group: 'Chat tile', defaultCombo: '' },
  { id: 'chat.allow', label: 'Chat: allow permission', group: 'Chat tile', defaultCombo: '' },
  { id: 'chat.allowSession', label: 'Chat: allow for session', group: 'Chat tile', defaultCombo: '' },
  { id: 'chat.deny', label: 'Chat: deny permission', group: 'Chat tile', defaultCombo: '' },
  { id: 'chat.revert', label: 'Chat: revert selected turn', group: 'Chat tile', defaultCombo: 'r' },
  { id: 'chat.fork', label: 'Chat: fork selected turn', group: 'Chat tile', defaultCombo: 'f' },
  { id: 'chat.find', label: 'Chat: find in thread', group: 'Chat tile', defaultCombo: 'mod+f' },
  { id: 'chat.interrupt', label: 'Chat: interrupt', group: 'Chat tile', defaultCombo: '' },
  { id: 'chat.steer', label: 'Chat: steer running turn', group: 'Chat tile', defaultCombo: 'mod+enter' },
  { id: 'chat.scrollBottom', label: 'Chat: scroll to bottom', group: 'Chat tile', defaultCombo: 'ctrl+end' },
  { id: 'prompt.hide', label: 'Prompt bar: hide or restore', group: 'Prompt bar', defaultCombo: '' },
  { id: 'prompt.tab', label: 'Prompt bar: focus prompt (Tab)', group: 'Prompt bar', defaultCombo: '' }
];

const overrides = (): Record<string, string> => getSetting<Record<string, string>>(BINDINGS_KEY, {});

export const getBinding = (id: CommandId): string => {
  const cmd = KEYBINDINGS.find((c) => c.id === id);
  return overrides()[id] ?? cmd?.defaultCombo ?? '';
};

export const setBinding = (id: CommandId, combo: string): Promise<void> =>
  setSetting(BINDINGS_KEY, { ...overrides(), [id]: combo });

export const resetBinding = (id: CommandId): Promise<void> => {
  const next = { ...overrides() };
  delete next[id];
  return setSetting(BINDINGS_KEY, next);
};

const MODS = new Set(['control', 'shift', 'alt', 'meta']);

const normKey = (e: KeyboardEvent): string => {
  const k = e.key.toLowerCase();
  if (k === ' ') return 'space';
  return k;
};

export const comboFromEvent = (e: KeyboardEvent): string | null => {
  if (MODS.has(e.key.toLowerCase())) return null;
  const parts: string[] = [];
  if (e.ctrlKey || e.metaKey) parts.push('mod');
  if (e.altKey) parts.push('alt');
  if (e.shiftKey) parts.push('shift');
  parts.push(normKey(e));
  return parts.join('+');
};

export const matchCombo = (e: KeyboardEvent, combo: string): boolean => {
  if (!combo) return false;
  const parts = combo.split('+');
  const key = parts[parts.length - 1];
  const want = new Set(parts.slice(0, -1));
  if ((e.ctrlKey || e.metaKey) !== want.has('mod')) return false;
  if (e.shiftKey !== want.has('shift')) return false;
  if (e.altKey !== want.has('alt')) return false;
  return normKey(e) === key;
};

export const matchCommand = (e: KeyboardEvent): CommandId | null => {
  for (const cmd of KEYBINDINGS) {
    if (matchCombo(e, getBinding(cmd.id))) return cmd.id;
  }
  return null;
};

let capturing = false;

export const setCapturing = (value: boolean): void => {
  capturing = value;
};

export const isCapturing = (): boolean => capturing;

const TOKENS: Record<string, string> = {
  'shift shift': 'Double Shift',
  mod: IS_MAC ? 'Cmd' : 'Ctrl',
  alt: IS_MAC ? 'Option' : 'Alt',
  shift: 'Shift',
  space: 'Space',
  escape: 'Esc',
  arrowup: 'Up',
  arrowdown: 'Down',
  arrowleft: 'Left',
  arrowright: 'Right'
};

export const formatCombo = (combo: string): string => {
  if (!combo) return 'Unset';
  return combo
    .split('+')
    .map((p) => TOKENS[p] ?? (p.length === 1 ? p.toUpperCase() : p.charAt(0).toUpperCase() + p.slice(1)))
    .join(' + ');
};
