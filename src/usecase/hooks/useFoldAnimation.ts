import React from 'react';

import { settleOverlayScroll } from '~/usecase/util/overlayScroll';

interface FoldAnimationOptions {
  live: boolean;
  keys: string[];
  foldCount: number;
  listRef: React.RefObject<HTMLElement | null>;
  ghostRef: React.RefObject<HTMLElement | null>;
  scrollRef: React.RefObject<HTMLElement | null>;
  followRef: React.RefObject<boolean>;
}

interface Fold {
  startedAt: number;
  known: Set<string>;
  ghosts: HTMLElement[];
  following: boolean;
  tops: Map<string, { top: number; opacity: number; visible: boolean }>;
}

const SLIDE_MS = 320;
const GHOST_MS = 160;
const ENTER_OFFSET_PX = 48;
const EASING = 'cubic-bezier(0.2, 0, 0, 1)';

const itemsOf = (list: HTMLElement, keys: string[]): [string, HTMLElement][] =>
  [...list.querySelectorAll<HTMLElement>(':scope > [data-index]')].flatMap((el): [string, HTMLElement][] => {
    const key = keys[Number(el.dataset.index)];
    return key === undefined ? [] : [[key, el]];
  });

interface CaptureOptions {
  list: HTMLElement;
  layer: HTMLElement;
  oldKeys: string[];
  newKeys: string[];
  following: boolean;
  scroller: HTMLElement;
}

const captureFold = ({ list, layer, oldKeys, newKeys, scroller, following }: CaptureOptions): Fold => {
  const view = scroller.getBoundingClientRect();
  const layerTop = layer.getBoundingClientRect().top;
  const kept = new Set(newKeys);
  const fold: Fold = { following, ghosts: [], tops: new Map(), known: new Set(oldKeys), startedAt: performance.now() };
  for (const [key, el] of itemsOf(list, oldKeys)) {
    const rect = el.getBoundingClientRect();
    const visible = rect.bottom > view.top && rect.top < view.bottom;
    const opacity = Number(getComputedStyle(el).opacity);
    fold.tops.set(key, { top: rect.top, opacity, visible });
    if (kept.has(key) || !visible) continue;
    const node = el.cloneNode(true) as HTMLElement;
    node.removeAttribute('data-index');
    node.style.transform = `translateY(${rect.top - layerTop}px)`;
    node.style.opacity = String(opacity);
    fold.ghosts.push(node);
  }
  return fold;
};

const enterFrames = (offset: number): Keyframe[] => [
  { opacity: 0, translate: `0 ${offset}px` },
  { opacity: 1, translate: '0 0' }
];

const itemFrames = (fold: Fold, key: string, top: number): Keyframe[] | null => {
  const old = fold.tops.get(key);
  if (old?.visible) {
    const shift = old.top - top;
    if (Math.abs(shift) < 1 && old.opacity === 1) return null;
    return [
      { opacity: old.opacity, translate: `0 ${shift}px` },
      { opacity: 1, translate: '0 0' }
    ];
  }
  if (!fold.known.has(key)) return enterFrames(0);
  return enterFrames(old && old.top > top ? ENTER_OFFSET_PX : -ENTER_OFFSET_PX);
};

// A finished turn drops its work rows at once; this slides what stays from where it was on screen and fades out what left.
export const useFoldAnimation = ({ live, keys, foldCount, listRef, ghostRef, scrollRef, followRef }: FoldAnimationOptions) => {
  const committed = React.useRef({ live, keys, foldCount });
  const foldRef = React.useRef<Fold | null>(null);
  const slides = React.useRef<Animation[]>([]);
  const frame = React.useRef(0);

  const previous = committed.current;
  const folding = previous.live && foldCount > previous.foldCount && keys.some((key) => previous.keys.includes(key));
  // Only the render still sees the old rows in the DOM.
  if (folding && !foldRef.current && listRef.current && ghostRef.current && scrollRef.current) {
    if (!window.matchMedia('(prefers-reduced-motion: reduce)').matches) {
      foldRef.current = captureFold({
        newKeys: keys,
        list: listRef.current,
        layer: ghostRef.current,
        oldKeys: previous.keys,
        scroller: scrollRef.current,
        following: followRef.current
      });
    }
  }

  const place = () => {
    const fold = foldRef.current;
    const list = listRef.current;
    const scroller = scrollRef.current;
    if (!fold || !list || !scroller) return;

    for (const slide of slides.current) slide.cancel();
    const bottom = settleOverlayScroll(scroller);
    if (fold.following) scroller.scrollTop = bottom;

    const view = scroller.getBoundingClientRect();
    const elapsed = performance.now() - fold.startedAt;
    const targets = itemsOf(list, committed.current.keys).map(([key, el]) => ({ key, el, rect: el.getBoundingClientRect() }));
    slides.current = targets.flatMap(({ key, el, rect }) => {
      if (rect.bottom <= view.top || rect.top >= view.bottom) return [];
      const frames = itemFrames(fold, key, rect.top);
      if (!frames) return [];
      const slide = el.animate(frames, { duration: SLIDE_MS, easing: EASING });
      slide.currentTime = elapsed;
      return [slide];
    });

    if (!ghostRef.current) return;
    for (const node of fold.ghosts.splice(0)) {
      ghostRef.current.append(node);
      node.animate([{ opacity: node.style.opacity || 1 }, { opacity: 0 }], { duration: GHOST_MS, fill: 'forwards' }).onfinish = () => node.remove();
    }
  };

  React.useLayoutEffect(() => {
    committed.current = { live, keys, foldCount };
    if (!foldRef.current) return;
    place();
    cancelAnimationFrame(frame.current);
    // The list measures new rows and reacts to the scroll over the next two frames, so positions settle only then.
    frame.current = requestAnimationFrame(() => {
      place();
      frame.current = requestAnimationFrame(() => {
        place();
        foldRef.current = null;
      });
    });
  });

  React.useEffect(
    () => () => {
      cancelAnimationFrame(frame.current);
      foldRef.current = null;
    },
    []
  );
};
