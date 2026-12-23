import { ViewPlugin } from '@codemirror/view';
import { OverlayScrollbars } from 'overlayscrollbars';

interface ScrollTimelineConstructor {
  new (options: { source: HTMLElement; axis: 'x' | 'y' }): AnimationTimeline;
}

interface Overflow {
  x: number;
  y: number;
}

const settlers = new WeakMap<HTMLElement, () => Overflow>();

// The bars live inside the scrolled element: without a timeline they trail the scroll by a frame.
const pinBars = (el: HTMLElement, instance: OverlayScrollbars): (() => void) => {
  const { scrollbarHorizontal, scrollbarVertical } = instance.elements();
  const bars = [scrollbarHorizontal.scrollbar, scrollbarVertical.scrollbar];
  const Timeline = (window as { ScrollTimeline?: ScrollTimelineConstructor }).ScrollTimeline;
  const timelines = Timeline && { x: new Timeline({ source: el, axis: 'x' }), y: new Timeline({ source: el, axis: 'y' }) };
  let animations: Animation[] = [];
  let pinned = '';

  const cancel = () => animations.forEach((animation) => animation.cancel());

  const pin = ({ x, y }: Overflow) => {
    const key = `${x}:${y}`;
    if (!timelines || key === pinned) return;
    pinned = key;
    cancel();
    const slides = [
      { timeline: timelines.x, transform: ['translateX(0px)', `translateX(${x}px)`], amount: x },
      { timeline: timelines.y, transform: ['translateY(0px)', `translateY(${y}px)`], amount: y }
    ].filter(({ amount }) => amount > 0);
    animations = bars.flatMap((bar) =>
      slides.map(({ timeline, transform }, at) =>
        bar.animate({ transform }, { timeline, fill: 'both', composite: at === 0 ? 'replace' : 'add' })
      )
    );
  };

  // Bars count as overflow themselves, so after the content shrinks they would hold the old scroll height open.
  const settle = (): Overflow => {
    for (const bar of bars) bar.style.display = 'none';
    const overflow = { x: Math.max(0, el.scrollWidth - el.clientWidth), y: Math.max(0, el.scrollHeight - el.clientHeight) };
    if (el.scrollTop > overflow.y) el.scrollTop = overflow.y;
    if (el.scrollLeft > overflow.x) el.scrollLeft = overflow.x;
    pin(overflow);
    for (const bar of bars) bar.style.display = '';
    return overflow;
  };

  const heights = new WeakMap<Element, number>();
  const sizes = new ResizeObserver((entries) => {
    let shrunk = false;
    for (const { target, contentRect } of entries) {
      if (contentRect.height < (heights.get(target) ?? 0)) shrunk = true;
      heights.set(target, contentRect.height);
    }
    if (!shrunk) return;
    settle();
    instance.update(true);
  });
  const watchContent = () => {
    for (const child of el.children) if (!bars.includes(child as HTMLElement)) sizes.observe(child);
  };
  const children = new MutationObserver(watchContent);

  pin(instance.state().overflowAmount);
  instance.on('updated', () => pin(instance.state().overflowAmount));
  watchContent();
  children.observe(el, { childList: true });
  settlers.set(el, settle);

  return () => {
    cancel();
    sizes.disconnect();
    children.disconnect();
    settlers.delete(el);
  };
};

export const settleOverlayScroll = (el: HTMLElement): number => settlers.get(el)?.().y ?? el.scrollHeight - el.clientHeight;

export const attachOverlayScroll = (el: HTMLElement): (() => void) => {
  const { overflowX } = getComputedStyle(el);
  const instance = OverlayScrollbars(
    { target: el, elements: { viewport: el } },
    {
      overflow: { x: overflowX === 'hidden' ? 'hidden' : 'scroll', y: 'scroll' },
      scrollbars: { theme: 'os-theme-app', autoHide: 'leave', autoHideDelay: 800 }
    }
  );
  const unpin = pinBars(el, instance);
  return () => {
    unpin();
    instance.destroy();
  };
};

export const overlayScroll = ViewPlugin.define((view) => {
  let detach = () => {};
  const frame = requestAnimationFrame(() => {
    detach = attachOverlayScroll(view.scrollDOM);
  });
  return {
    destroy: () => {
      cancelAnimationFrame(frame);
      detach();
    }
  };
});
