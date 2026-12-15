import { describe, expect, it } from 'bun:test';
import type { Tile } from '~/domain/interfaces/canvas.interface';
import { matchesTileQuery, relativeTime, shortLocation, stateLabel } from './recentTile';

describe('relativeTime', () => {
  it('returns now for sub-minute diff', () => {
    expect(relativeTime(1000, 1000 + 59_999)).toBe('now');
  });

  it('returns minutes', () => {
    expect(relativeTime(0, 5 * 60_000)).toBe('5m');
  });

  it('returns hours', () => {
    expect(relativeTime(0, 3 * 3600_000)).toBe('3h');
  });

  it('returns days', () => {
    expect(relativeTime(0, 2 * 24 * 3600_000)).toBe('2d');
  });
});

describe('shortLocation', () => {
  it('returns ~ for home dir', () => {
    expect(shortLocation('C:\\Users\\alice')).toBe('~');
  });

  it('returns ~/subdir for one level under home', () => {
    expect(shortLocation('C:\\Users\\alice\\projects')).toBe('~/projects');
  });

  it('returns last two segments for deep path', () => {
    expect(shortLocation('C:\\Users\\alice\\projects\\myapp\\src')).toBe('~/myapp/src');
  });

  it('returns last two segments for non-home path', () => {
    expect(shortLocation('/var/www/app')).toBe('www/app');
  });

  it('handles unix home', () => {
    expect(shortLocation('/home/bob')).toBe('~');
  });
});

describe('stateLabel', () => {
  it('returns Sleeping when dormant', () => {
    expect(stateLabel('working', true)).toBe('Sleeping');
  });

  it('returns Needs you for waiting', () => {
    expect(stateLabel('waiting', false)).toBe('Needs you');
  });

  it('returns Working for working', () => {
    expect(stateLabel('working', false)).toBe('Working');
  });

  it('returns null otherwise', () => {
    expect(stateLabel(null, false)).toBeNull();
    expect(stateLabel('done', false)).toBeNull();
  });
});

const makeTile = (overrides: Partial<Tile> = {}): Tile => ({
  id: 'tile-1',
  type: 'term',
  x: 0,
  y: 0,
  width: 400,
  height: 300,
  zIndex: 1,
  ...overrides
});

describe('matchesTileQuery', () => {
  it('returns true for empty needle', () => {
    expect(matchesTileQuery(makeTile(), '', {})).toBe(true);
  });

  it('matches tile cwd', () => {
    const tile = makeTile({ cwd: '/home/alice/panorama' });
    expect(matchesTileQuery(tile, 'panorama', {})).toBe(true);
  });

  it('matches group title from extras', () => {
    const tile = makeTile();
    expect(matchesTileQuery(tile, 'myproject', { groupTitle: 'MyProject' })).toBe(true);
  });

  it('matches agent name from extras', () => {
    const tile = makeTile();
    expect(matchesTileQuery(tile, 'claude', { agent: 'claude' })).toBe(true);
  });

  it('matches model from extras', () => {
    const tile = makeTile();
    expect(matchesTileQuery(tile, 'sonnet', { model: 'claude-sonnet-4-5' })).toBe(true);
  });

  it('returns false for non-matching needle', () => {
    const tile = makeTile({ cwd: '/home/alice/panorama' });
    expect(matchesTileQuery(tile, 'xyz999', {})).toBe(false);
  });
});
