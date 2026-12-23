import { expect, test } from 'bun:test';

import { chatShift } from './chatShift';

const shift = (left: number, right: number, windowWidth = 1920) => chatShift({ left, right }, windowWidth, null);

test('chatShift keeps the chat in the middle of the window whichever sidebar is open', () => {
  expect(shift(8, 1912)).toBe(0);
  expect(shift(316, 1912)).toBe(-154);
  expect(shift(8, 1604)).toBe(154);
  expect(shift(316, 1604)).toBe(0);
});

test('chatShift keeps room for the side lists', () => {
  expect(shift(286, 1586, 1595)).toBe(-50);
  expect(shift(286, 1486, 1495)).toBe(0);
  expect(shift(286, 986, 995)).toBe(0);
});

test('chatShift keeps the chat still while a sidebar slides in', () => {
  const steps = [0, 100, 200, 308];
  const leftSlide = steps.map((offset) => {
    const panel = { left: 8 + offset, right: 1912 + offset };
    return 960 + offset + chatShift(panel, 1920, { side: 'left', full: 308, offset, center: panel });
  });
  const panel = { left: 316, right: 1912 };
  const rightSlide = steps.map((offset) => 1114 + chatShift(panel, 1920, { side: 'right', full: 308, offset, center: panel }));
  expect(leftSlide).toEqual([960, 960, 960, 960]);
  expect(rightSlide).toEqual([960, 960, 960, 960]);
});
