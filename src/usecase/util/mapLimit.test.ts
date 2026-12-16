import { expect, test } from 'bun:test';

import { mapLimit } from '~/usecase/util/mapLimit';

test('keeps order and never runs more than the limit at once', async () => {
  let running = 0;
  let peak = 0;
  const run = async (n: number) => {
    running++;
    peak = Math.max(peak, running);
    await new Promise((resolve) => setTimeout(resolve, 5 - (n % 3)));
    running--;
    return n * 2;
  };
  const out = await mapLimit([1, 2, 3, 4, 5, 6, 7, 8, 9], 3, run);
  expect(out).toEqual([2, 4, 6, 8, 10, 12, 14, 16, 18]);
  expect(peak).toBe(3);
});

test('rejects when one item fails', async () => {
  const run = async (n: number) => {
    if (n === 2) throw new Error('boom');
    return n;
  };
  await expect(mapLimit([1, 2, 3], 2, run)).rejects.toThrow('boom');
});
