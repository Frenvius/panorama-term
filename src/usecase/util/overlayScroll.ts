import { ViewPlugin } from '@codemirror/view';
import { OverlayScrollbars } from 'overlayscrollbars';

interface ScrollTimelineConstructor {
  new (options: { source: HTMLElement; axis: 'x' | 'y' }): AnimationTimeline;
}

// The bars live inside the scrolled element: without a timeline they trail the scroll by a frame.
const pinBars = (el: HTMLElement, instance: OverlayScrollbars): (() => void) => {
  const Timeline = (window as { ScrollTimeline?: ScrollTimelineConstructor }).ScrollTimeline;
  if (!Timeline) return () => {};
  const { scrollbarHorizontal, scrollbarVertical } = instance.elements();
  const bars = [scrollbarHorizontal.scrollbar, scrollbarVertical.scrollbar];
  const timelines = { x: new Timeline({ source: el, axis: 'x' }), y: new Timeline({ source: el, axis: 'y' }) };
  let animations: Animation[] = [];
  let pinned = '';

  const cancel = () => animations.forEach((animation) => animation.cancel());

  const pin = () => {
    const { x, y } = instance.state().overflowAmount;
    const key = `${x}:${y}`;
    if (key === pinned) return;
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

  pin();
  instance.on('updated', pin);
  return cancel;
};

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
