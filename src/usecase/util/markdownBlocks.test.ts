import { expect, test } from 'bun:test';

import { splitMarkdownBlocks } from './markdownBlocks';

test('splits on blank lines outside fences', () => {
  expect(splitMarkdownBlocks('first para\n\nsecond para')).toEqual(['first para', 'second para']);
});

test('keeps a single block when there are no blank lines', () => {
  expect(splitMarkdownBlocks('line one\nline two')).toEqual(['line one\nline two']);
});

test('keeps blank lines inside backtick fences', () => {
  expect(splitMarkdownBlocks('```\na\n\nb\n```')).toEqual(['```\na\n\nb\n```']);
});

test('handles tilde fences, info strings and trailing blocks', () => {
  expect(splitMarkdownBlocks('~~~js\na\n\nb\n~~~\n\nc')).toEqual(['~~~js\na\n\nb\n~~~', 'c']);
});

test('requires the closing fence to match the opening marker', () => {
  expect(splitMarkdownBlocks('````\na\n```\nb\n````')).toEqual(['````\na\n```\nb\n````']);
});

test('treats an unclosed fence as one open block', () => {
  expect(splitMarkdownBlocks('```\na\n\nb')).toEqual(['```\na\n\nb']);
});

test('falls back to whole text for link reference definitions', () => {
  const text = '[foo]: https://example.com\n\nsee [foo] here';
  expect(splitMarkdownBlocks(text)).toEqual([text]);
});

test('falls back to whole text for footnotes', () => {
  const text = 'body text\n\n[^1]: the note';
  expect(splitMarkdownBlocks(text)).toEqual([text]);
});

test('definitions inside code fences stay incremental', () => {
  const text = '```\n[foo]: https://x\n```\n\nbody';
  expect(splitMarkdownBlocks(text)).toEqual(['```\n[foo]: https://x\n```', 'body']);
});

test('empty text yields one block', () => {
  expect(splitMarkdownBlocks('')).toEqual(['']);
});