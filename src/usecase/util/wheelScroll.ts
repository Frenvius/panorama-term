import type React from 'react';

const SCROLLABLE = /auto|scroll/;

const scrollsOn = (el: Element, horizontal: boolean): boolean => {
  const { overflowX, overflowY } = getComputedStyle(el);
  return horizontal
    ? SCROLLABLE.test(overflowX) && el.scrollWidth > el.clientWidth
    : SCROLLABLE.test(overflowY) && el.scrollHeight > el.clientHeight;
};

// A list at its end still holds the wheel, otherwise the canvas would start zooming mid-scroll.
export const holdWheelOverScroller = (e: React.WheelEvent): void => {
  if (e.ctrlKey) return;
  const horizontal = e.shiftKey || Math.abs(e.deltaX) > Math.abs(e.deltaY);
  for (let el = e.target as Element | null; el && el !== e.currentTarget; el = el.parentElement) {
    if (!scrollsOn(el, horizontal)) continue;
    e.stopPropagation();
    return;
  }
};
