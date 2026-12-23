import type { ChatLogRow } from '~/usecase/converter/chatSession.converter';

import { test, expect, describe } from 'bun:test';

import { buildChatDisplayItems } from './displayItems';

const user = (id: string): ChatLogRow => ({ id, kind: 'user', text: id, images: [], turn: 1, at: 1000 });
const say = (id: string): ChatLogRow => ({ id, kind: 'assistant', messageId: id, text: id, streaming: false });
const tool = (id: string): ChatLogRow => ({ id, kind: 'tool', callId: id, toolKind: 'command', title: 'Bash', input: {}, output: '', status: 'ok' });
const turn = (id: string): ChatLogRow => ({
  id,
  kind: 'turn',
  turn: 1,
  usage: null,
  costUsd: null,
  rateLimit: null,
  checkpoint: null,
  startedAt: 0,
  completedAt: 135_000
});

const stopped = (id: string): ChatLogRow => ({ id, kind: 'interrupted', startedAt: 0, completedAt: 12_000 });

const FOLDED: ReadonlySet<string> = new Set();

const shape = (rows: ChatLogRow[], running = false, expandedIds = FOLDED) =>
  buildChatDisplayItems(rows, running, expandedIds).map((item) => {
    if (item.kind === 'row') return item.row.id;
    if (item.kind === 'working') return 'working';
    return `${item.kind}:${item.rows.map((r) => r.id).join(',')}`;
  });

describe('buildChatDisplayItems', () => {
  test('folds work and intermediate text below the final answer', () => {
    expect(shape([user('u'), say('a1'), tool('t1'), say('a2'), turn('end')])).toEqual(['u', 'a2', 'work:a1,t1']);
  });

  test('opens finished work as the turn looked while it ran', () => {
    const rows = [user('u'), say('a1'), tool('t1'), say('a2'), tool('t2'), say('a3'), turn('end')];
    expect(shape(rows, false, new Set(['wa1']))).toEqual(['u', 'a1', 'group:t1', 'a2', 'group:t2', 'a3', 'work:a1,t1,a2,t2']);
    const answer = buildChatDisplayItems(rows, false, new Set(['wa1']))[5];
    expect(answer).toMatchObject({ kind: 'row', at: 135_000 });
  });

  test('labels a finished turn with its duration', () => {
    const items = buildChatDisplayItems([user('u'), tool('t1'), say('a'), turn('end')], false, FOLDED);
    expect(items[2]).toMatchObject({ kind: 'work', label: 'Worked for 2m 15s' });
  });

  test('streams the open last turn live and folds finished ones', () => {
    const rows = [user('u1'), tool('t1'), say('a1'), turn('e1'), user('u2'), tool('t2'), say('a2'), tool('t3')];
    expect(shape(rows, true)).toEqual(['u1', 'a1', 'work:t1', 'u2', 'group:t2', 'a2', 'group:t3', 'working']);
  });

  test('counts the activity from the user message', () => {
    const items = buildChatDisplayItems([user('u'), tool('t1')], true, FOLDED);
    expect(items[items.length - 1]).toMatchObject({ kind: 'working', startedAt: 1000 });
  });

  test('shows the activity last while running after a finished turn', () => {
    expect(shape([user('u'), say('a'), turn('end')], true)).toEqual(['u', 'a', 'working']);
  });

  test('keeps pending permissions visible', () => {
    const pending: ChatLogRow = { id: 'p', kind: 'permission', requestId: 'r', callId: null, toolKind: 'command', title: 'Bash', detail: '', decision: null };
    expect(shape([user('u'), tool('t1'), pending, turn('end')])).toEqual(['u', 'p', 'work:t1']);
  });

  test('times the user message and the final answer only', () => {
    const items = buildChatDisplayItems([user('u'), say('a1'), tool('t1'), say('a2'), say('a3'), turn('end')], false, FOLDED);
    const times = items.flatMap((item) => (item.kind === 'row' ? [[item.row.id, item.at ?? null]] : []));
    expect(times).toEqual([['u', 1000], ['a2', null], ['a3', 135_000]]);
  });

  test('keeps the latest stopped turn open', () => {
    expect(shape([user('u'), tool('t1'), say('a1'), tool('t2'), stopped('end')])).toEqual(['u', 'group:t1', 'a1', 'group:t2', 'end']);
  });

  test('folds a stopped turn once a newer message arrives, keeping its last text', () => {
    const rows = [user('u1'), say('a1'), tool('t1'), say('a2'), tool('t2'), stopped('end'), user('u2')];
    expect(shape(rows, true)).toEqual(['u1', 'a2', 'work:a1,t1,t2', 'u2', 'working']);
    expect(buildChatDisplayItems(rows, true, FOLDED)[2]).toMatchObject({ label: 'You stopped after 12s' });
  });

  test('a stopped turn with nothing to fold keeps its stop row', () => {
    expect(shape([user('u1'), say('a1'), stopped('end'), user('u2')])).toEqual(['u1', 'a1', 'end', 'u2']);
  });

  test('plain reply without tools has no work group', () => {
    expect(shape([user('u'), say('a'), turn('end')])).toEqual(['u', 'a']);
  });
});
