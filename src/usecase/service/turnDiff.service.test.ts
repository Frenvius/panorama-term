import { afterEach, describe, expect, test } from 'bun:test';

import { turnDiffService } from '~/usecase/service/turnDiff.service';

const realFetch = globalThis.fetch;

const stubFetch = (body: unknown) => {
  let calls = 0;
  globalThis.fetch = (async () => {
    calls++;
    return new Response(JSON.stringify(body), { status: 200 });
  }) as unknown as typeof fetch;
  return () => calls;
};

afterEach(() => {
  globalThis.fetch = realFetch;
});

describe('turnDiffService', () => {
  test('rejects an error body served with status 200 and does not cache it', async () => {
    const calls = stubFetch({ error: 'no checkpoint for turn 3' });
    await expect(turnDiffService.get('s-err', 3)).rejects.toThrow('no checkpoint for turn 3');
    await expect(turnDiffService.get('s-err', 3)).rejects.toThrow();
    expect(calls()).toBe(2);
  });

  test('invalidate drops cached turns of that session only', async () => {
    const calls = stubFetch({ files: [{ path: 'a.ts', status: 'M', patch: '+x' }], truncated: true });
    expect(await turnDiffService.get('s-a', 0)).toEqual({ files: [{ path: 'a.ts', status: 'M', patch: '+x' }], truncated: true });
    await turnDiffService.get('s-b', 0);
    await turnDiffService.get('s-a', 0);
    expect(calls()).toBe(2);
    turnDiffService.invalidate('s-a');
    await turnDiffService.get('s-a', 0);
    await turnDiffService.get('s-b', 0);
    expect(calls()).toBe(3);
  });
});
