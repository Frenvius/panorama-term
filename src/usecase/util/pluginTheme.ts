import type { PluginTheme } from '~/domain/interfaces/plugin.interface';

import { isInside, isRecord, isText } from '~/usecase/util/pluginFields';

export const THEME_COLORS = [
  'surface-1',
  'surface-2',
  'surface-3',
  'border-1',
  'border-2',
  'border-3',
  'surface-popup',
  'line-island',
  'line-island-active',
  'line-divider',
  'line-control',
  'line-control-active',
  'line-field',
  'line-field-active',
  'line-popup',
  'control-fill',
  'field-fill',
  'text-1',
  'text-strong',
  'text-muted',
  'text-dim',
  'accent',
  'danger',
  'warning',
  'success',
  'on-accent',
  'on-danger',
  'selected-fill',
  'segment-active',
  'scrollbar-ink',
  'scrim',
  'status-busy',
  'status-idle',
  'status-alert',
  'diff-add',
  'diff-del',
  'diff-modify',
  'git-added',
  'git-modified',
  'git-deleted',
  'git-renamed',
  'git-untracked',
  'git-conflicted',
  'chat-warning',
  'chat-success',
  'chat-ask',
  'chat-ask-strong',
  'chat-ask-ink',
  'chat-code',
  'chat-diff-add-bg',
  'chat-diff-del-bg',
  'chat-diff-add-sign',
  'chat-diff-del-sign',
  'term-selection',
  'term-search',
  'term-search-active',
  'canvas-dot',
  'minimap-tile',
  'radius-xs',
  'radius-sm',
  'radius-md',
  'radius-lg',
  'radius-xl',
  'run-glyph',
  'run-fill',
  'run-on-fill',
  'stop-fill',
  'stop-on-fill',
  'fill-hover',
  'fill-press',
  'hover-1',
  'hover-2',
  'hover-3',
  'hover-soft',
  'pill-bg',
  'minimap-bg',
  'note-surface',
  'note-ink',
  'shadow-island',
  'shadow-tile',
  'shadow-pop',
  'shadow-modal',
  'shiki-foreground',
  'shiki-token-comment',
  'shiki-token-punctuation',
  'shiki-token-link',
  'shiki-token-keyword',
  'shiki-token-string',
  'shiki-token-string-expression',
  'shiki-token-constant',
  'shiki-token-parameter',
  'shiki-token-function',
  'tile-alpha',
  'tile-chrome-alpha',
  'tile-blur'
];

const BORDERED: Record<string, string> = {
  'line-island': 'var(--border-1)',
  'line-island-active': 'var(--border-3)',
  'line-divider': 'var(--border-1)',
  'line-control': 'var(--border-2)',
  'line-control-active': 'var(--border-3)',
  'line-field': 'var(--border-2)',
  'line-field-active': 'var(--border-3)',
  'line-popup': 'var(--border-2)',
  'control-fill': 'transparent'
};

const RANGES: Record<string, [number, number, string]> = {
  'tile-alpha': [30, 100, '%'],
  'tile-chrome-alpha': [30, 100, '%'],
  'tile-blur': [0, 32, 'px'],
  'radius-xs': [0, 24, 'px'],
  'radius-sm': [0, 24, 'px'],
  'radius-md': [0, 24, 'px'],
  'radius-lg': [0, 24, 'px'],
  'radius-xl': [0, 24, 'px']
};

const IMAGE = /\.(svg|png|gif|webp|avif|jpe?g)$/i;

const ID = /^[a-z0-9]+(-[a-z0-9]+)*$/;
const KNOWN = new Set(THEME_COLORS);

// The built-in themes draw faint hairlines; a theme that picks border colors expects to see them.
export const withBorderLines = (colors: Record<string, string>): Record<string, string> =>
  ['border-1', 'border-2', 'border-3'].some((name) => name in colors) ? { ...BORDERED, ...colors } : colors;

const inRange = (value: string, [min, max, unit]: [number, number, string]): boolean => {
  const n = value.endsWith(unit) ? Number(value.slice(0, -unit.length)) : NaN;
  return n >= min && n <= max;
};

const parseColors = (value: unknown, where: string): Pick<PluginTheme, 'colors' | 'ignored'> | string => {
  if (value === undefined) return { colors: {} };
  if (!isRecord(value)) return `${where} "colors" must be an object`;
  const colors: Record<string, string> = {};
  const ignored: string[] = [];
  for (const [key, color] of Object.entries(value)) {
    if (!KNOWN.has(key)) {
      ignored.push(key);
      continue;
    }
    if (!isText(color)) return `${where} color "${key}" must be text`;
    const range = RANGES[key];
    if (range && !inRange(color, range)) return `${where} "${key}" must be ${range[0]}${range[2]} to ${range[1]}${range[2]}`;
    colors[key] = color;
  }
  return ignored.length ? { colors, ignored } : { colors };
};

const parseTerminal = (value: unknown, where: string): PluginTheme['terminal'] | string => {
  if (value === undefined) return {};
  if (!isRecord(value)) return `${where} "terminal" must be an object`;
  const { foreground, cursor, ansi } = value;
  if (foreground !== undefined && !isText(foreground)) return `${where} terminal "foreground" must be text`;
  if (cursor !== undefined && !isText(cursor)) return `${where} terminal "cursor" must be text`;
  if (ansi !== undefined && !(Array.isArray(ansi) && ansi.length === 16 && ansi.every(isText))) {
    return `${where} terminal "ansi" must list 16 colors`;
  }
  return { foreground, cursor, ansi } as PluginTheme['terminal'];
};

const parseBackground = (value: unknown, where: string): PluginTheme['background'] | string => {
  if (value === undefined) return undefined;
  if (!isRecord(value)) return `${where} "background" must be an object`;
  const { image, opacity = 1 } = value;
  if (typeof image !== 'string' || !isInside(image) || !IMAGE.test(image)) {
    return `${where} background "image" must be an image file inside the plugin`;
  }
  if (typeof opacity !== 'number' || opacity < 0 || opacity > 1) return `${where} background "opacity" must be 0 to 1`;
  return { image, opacity };
};

const parseTheme = (value: unknown, index: number): PluginTheme | string => {
  const where = `themes[${index}]`;
  if (!isRecord(value)) return `${where} must be an object`;
  const { id, label, kind } = value;
  if (!isText(id) || !ID.test(id)) return `${where} "id" must use lowercase letters, digits and dashes`;
  if (!isText(label)) return `${where} "label" is required`;
  if (kind !== 'dark' && kind !== 'light') return `${where} "kind" must be "dark" or "light"`;
  const parsed = parseColors(value.colors, where);
  if (typeof parsed === 'string') return parsed;
  const terminal = parseTerminal(value.terminal, where);
  if (typeof terminal === 'string') return terminal;
  const background = parseBackground(value.background, where);
  if (typeof background === 'string') return background;
  return { id, label, kind, ...parsed, terminal, background };
};

export const parseThemes = (value: unknown): PluginTheme[] | string => {
  if (value === undefined) return [];
  if (!Array.isArray(value)) return '"themes" must be a list';
  const themes: PluginTheme[] = [];
  for (const [index, entry] of value.entries()) {
    const theme = parseTheme(entry, index);
    if (typeof theme === 'string') return theme;
    if (themes.some((t) => t.id === theme.id)) return `themes[${index}] repeats the id "${theme.id}"`;
    themes.push(theme);
  }
  return themes;
};
