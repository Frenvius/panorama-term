import type { ChatLogRow } from '~/usecase/converter/chatSession.converter';

import { expect, test } from 'bun:test';

import { chatFiles, turnTodos, turnRowsOf, toTreeFile, chatPrompts, chatFileTree } from './chatOutline';

const user = (id: string, text = id): ChatLogRow => ({ id, kind: 'user', text, images: [], turn: 0, at: null });
const edit = (id: string, input: unknown, status: 'ok' | 'error' = 'ok'): ChatLogRow => ({
  id,
  kind: 'tool',
  callId: id,
  toolKind: 'file_edit',
  title: 'Edit',
  input,
  output: '',
  status
});

test('chatPrompts lists user messages and names image-only ones', () => {
  expect(chatPrompts([user('a', ' hi '), edit('t', {}), user('b', ''), user('c', '[Image #1]')])).toEqual([
    { id: 'a', text: 'hi' },
    { id: 'b', text: 'Image' },
    { id: 'c', text: 'Image' }
  ]);
});

test('turnRowsOf stops at the next prompt', () => {
  const rows = [user('a'), edit('t1', {}), user('b'), edit('t2', {})];
  expect(turnRowsOf(rows, 'a').map((row) => row.id)).toEqual(['a', 't1']);
  expect(turnRowsOf(rows, 'b').map((row) => row.id)).toEqual(['b', 't2']);
  expect(turnRowsOf(rows, null)).toEqual([]);
});

const end = (turn: number): ChatLogRow => ({
  id: `end${turn}`,
  kind: 'turn',
  turn,
  usage: null,
  costUsd: null,
  rateLimit: null,
  startedAt: null,
  completedAt: null,
  checkpoint: { turn, files: 1, added: 0, removed: 0 }
});

test('chatFiles sums a file over every turn, latest first, and skips failed edits', () => {
  const rows = [
    user('a'),
    edit('t1', { file_path: 'a.ts', content: 'x\ny' }),
    edit('t2', { file_path: 'b.ts', content: 'x' }),
    edit('t3', { file_path: 'c.ts', content: 'x' }, 'error'),
    user('b'),
    edit('t4', { file_path: 'a.ts', old_string: 'x', new_string: 'z' })
  ];
  expect(chatFiles(rows, new Map(), '')).toEqual([
    { path: 'a.ts', added: 3, removed: 1 },
    { path: 'b.ts', added: 1, removed: 0 }
  ]);
});

test('chatFiles reads patch based changes', () => {
  const diff = '@@ -1 +1,2 @@\n-old\n+new\n+more';
  expect(chatFiles([edit('t1', { changes: [{ path: 'a.ts', diff }] })], new Map(), '')).toEqual([{ path: 'a.ts', added: 2, removed: 1 }]);
});

test('chatFiles takes checkpoint counts, adds files changed by commands and keeps files outside the repo', () => {
  const rows = [
    user('a'),
    edit('t1', { file_path: 'D:\\repo\\src\\a.ts', content: 'x' }),
    edit('t2', { file_path: 'D:\\repo\\src\\a.ts', content: 'x' }),
    edit('t3', { file_path: 'C:\\other\\c.ts', content: 'x' }),
    end(0),
    user('b'),
    edit('t4', { file_path: 'D:\\repo\\src\\a.ts', content: 'x' })
  ];
  const stats = new Map([[0, [{ path: 'src/a.ts', added: 5, removed: 2 }, { path: 'src/b.ts', added: 1, removed: 0 }]]]);
  expect(chatFiles(rows, stats, 'D:\\repo')).toEqual([
    { path: 'src/a.ts', added: 6, removed: 2 },
    { path: 'C:\\other\\c.ts', added: 1, removed: 0 },
    { path: 'src/b.ts', added: 1, removed: 0 }
  ]);
});

test('chatFiles ignores the checkpoint of a turn without tool calls', () => {
  expect(chatFiles([user('a'), end(0)], new Map([[0, [{ path: 'a.ts', added: 1, removed: 0 }]]]), '')).toEqual([]);
});

test('turnTodos returns the todo list of the turn', () => {
  expect(turnTodos([user('a'), { id: 'td', kind: 'todo', items: [{ text: 'x', status: 'pending' }] }])).toEqual([{ text: 'x', status: 'pending' }]);
});

test('chatFileTree joins single-child folders and accepts both separators', () => {
  const file = (path: string) => toTreeFile({ path, added: 1, removed: 0 });
  const labels = (nodes: ReturnType<typeof chatFileTree>): unknown[] =>
    nodes.map((node) => (node.kind === 'folder' ? [node.name, labels(node.children)] : node.change.name));
  const tree = chatFileTree(['src/ui/b/z.ts', 'README.md', 'src\\ui\\a\\deep\\x.ts', 'src/ui/b/a.ts'].map(file));
  expect(labels(tree)).toEqual([
    [
      'src/ui',
      [
        ['a/deep', ['x.ts']],
        ['b', ['a.ts', 'z.ts']]
      ]
    ],
    'README.md'
  ]);
});

test('chatFiles matches absolute checkpoint paths with relative tool paths', () => {
  const rows = [user('a'), edit('t1', { file_path: 'src/a.ts', content: 'x' }), end(0)];
  const stats = new Map([[0, [{ path: 'D:/repo/src/a.ts', added: 5, removed: 2 }, { path: 'D:/repo/b.ts', added: 1, removed: 0 }]]]);
  expect(chatFiles(rows, stats, 'D:\\repo')).toEqual([
    { path: 'b.ts', added: 1, removed: 0 },
    { path: 'src/a.ts', added: 5, removed: 2 }
  ]);
});
