import type { SuggestTrigger } from './types';

export const NO_MATCH = 4;

export const slashScore = (command: { name: string; desc: string; aliases?: string[] }, query: string): number => {
  const typed = `/${query}`;
  const names = [command.name, ...(command.aliases ?? [])].map((n) => n.toLowerCase());
  if (names.includes(typed)) return 0;
  if (names.some((n) => n.startsWith(typed))) return 1;
  if (names.some((n) => n.includes(query))) return 2;
  return command.desc.toLowerCase().includes(query) ? 3 : NO_MATCH;
};

export const detectSuggestTrigger = (text: string, caret: number, argCommands: string[] = [], mentionEnabled = false): SuggestTrigger => {
  const before = text.slice(0, caret);
  const modelMatch = before.match(/^\/model\s+(\S*)$/);
  if (modelMatch) return { kind: 'model', query: modelMatch[1] ?? '' };
  const effortMatch = before.match(/^\/effort\s+(\S*)$/);
  if (effortMatch) return { kind: 'effort', query: effortMatch[1] ?? '' };
  const argMatch = before.match(/^(\/\S+)\s+(\S*)$/);
  if (argMatch?.[1] && argCommands.includes(argMatch[1])) return { kind: 'arg', query: argMatch[2] ?? '', command: argMatch[1] };
  if (/^\/\S*$/.test(before)) return { kind: 'slash', query: before.slice(1) };
  if (mentionEnabled) {
    const mention = before.match(/(?:^|\s)@(\S+)$/);
    if (mention) return { kind: 'file', query: mention[1] ?? '' };
  }
  return null;
};