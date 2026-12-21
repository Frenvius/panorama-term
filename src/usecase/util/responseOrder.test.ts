import { expect, test } from 'bun:test';

import { createResponseOrder } from '~/usecase/util/responseOrder';

test('drops a response older than the one already applied', () => {
  const issue = createResponseOrder();
  const first = issue();
  const second = issue();
  expect(second()).toBe(true);
  expect(first()).toBe(false);
});

test('applies in-order responses while newer requests are pending', () => {
  const issue = createResponseOrder();
  const first = issue();
  const second = issue();
  expect(first()).toBe(true);
  expect(second()).toBe(true);
});
