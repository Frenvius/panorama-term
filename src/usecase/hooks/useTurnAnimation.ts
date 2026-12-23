import React from 'react';

import { settleOverlayScroll } from '~/usecase/util/overlayScroll';

interface TurnState {
  live: boolean;
  keys: string[];
  foldCount: number;
  openTurns: string;
  sentKey: string | null;
}

interface TurnAnimationOptions extends TurnState {
  listRef: React.RefObject<HTMLElement | null>;
  ghostRef: React.RefObject<HTMLElement | null>;
  scrollRef: React.RefObject<HTMLElement | null>;
  followRef: React.RefObject<boolean>;
}

interface Transition {
  startedAt: number;
  known: Set<string>;
  grown: boolean;
  ghosts: HTMLElement[];
  following: boolean;
  sentKey: string | null;
  tops: Map<string, { top: number; opacity: number; visible: boolean }>;
}

const SLIDE_MS = 320;
const GHOST_MS = 160;
const ENTER_OFFSET_PX = 48;
const SENT_RISE_PX = 96;
const SENT_SCALE = 0.96;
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
  sentKey: string | null;
  scroller: HTMLElement;
}

const captureRows = ({ list, layer, oldKeys, newKeys, sentKey, scroller, following }: CaptureOptions): Transition => {
  const view = scroller.getBoundingClientRect();
  const layerTop = layer.getBoundingClientRect().top;
  const kept = new Set(newKeys);
  const transition: Transition = { sentKey, following, grown: false, ghosts: [], tops: new Map(), known: new Set(oldKeys), startedAt: performance.now() };
  for (const [key, el] of itemsOf(list, oldKeys)) {
    const rect = el.getBoundingClientRect();
    const visible = rect.bottom > view.top && rect.top < view.bottom;
    const opacity = Number(getComputedStyle(el).opacity);
    transition.tops.set(key, { top: rect.top, opacity, visible });
    if (kept.has(key) || !visible) continue;
    const node = el.cloneNode(true) as HTMLElement;
    node.removeAttribute('data-index');
    node.style.transform = `translateY(${rect.top - layerTop}px)`;
    node.style.opacity = String(opacity);
    transition.ghosts.push(node);
  }
  return transition;
};

const enterFrames = (offset: number): Keyframe[] => [
  { opacity: 0, translate: `0 ${offset}px` },
  { opacity: 1, translate: '0 0' }
];

const itemFrames = (transition: Transition, key: string, top: number): Keyframe[] | null => {
  const old = transition.tops.get(key);
  if (old?.visible) {
    const shift = old.top - top;
    if (Math.abs(shift) < 1 && old.opacity === 1) return null;
    return [
      { opacity: old.opacity, translate: `0 ${shift}px` },
      { opacity: 1, translate: '0 0' }
    ];
  }
  if (!transition.known.has(key)) return enterFrames(0);
  return enterFrames(old && old.top > top ? ENTER_OFFSET_PX : -ENTER_OFFSET_PX);
};

interface Target {
  key: string;
  rect: DOMRect;
  el: HTMLElement;
}

const listShift = (transition: Transition, targets: Target[]): number => {
  for (const { key, rect } of targets) {
    const old = transition.tops.get(key);
    if (old?.visible) return old.top - rect.top;
  }
  return 0;
};

// The rows below a sent message wait until it has risen past them.
const AFTER_SENT_FRAMES: Keyframe[] = [{ opacity: 0 }, { opacity: 0, offset: 0.3 }, { opacity: 1 }];

const growSent = (el: HTMLElement) => {
  const row = el.firstElementChild;
  if (!row) return;
  row.animate(
    [
      { scale: SENT_SCALE, transformOrigin: '100% 100%' },
      { scale: 1, transformOrigin: '100% 100%' }
    ],
    { duration: SLIDE_MS, easing: EASING }
  );
};

const newlySent = (previous: TurnState, { keys, sentKey }: TurnState): string | null => {
  if (sentKey === null || previous.keys.includes(sentKey)) return null;
  const opensChat = previous.keys.length === 0 && keys[0] === sentKey;
  return opensChat || keys.some((key) => previous.keys.includes(key)) ? sentKey : null;
};

// Sending a message, finishing a turn or opening and closing a finished one swaps rows at once; this slides what stays from where it was on screen, raises the sent message from the composer and fades out what left.
export const useTurnAnimation = ({ live, keys, sentKey, foldCount, openTurns, listRef, ghostRef, scrollRef, followRef }: TurnAnimationOptions) => {
  const committed = React.useRef({ live, keys, sentKey, foldCount, openTurns });
  const transitionRef = React.useRef<Transition | null>(null);
  const slides = React.useRef<Animation[]>([]);
  const frame = React.useRef(0);

  const previous = committed.current;
  const kept = keys.some((key) => previous.keys.includes(key));
  const folding = kept && previous.live && foldCount > previous.foldCount;
  const starting = kept && live && !previous.live;
  const toggling = kept && openTurns !== previous.openTurns;
  const sent = newlySent(previous, { live, keys, sentKey, foldCount, openTurns });
  // The running status can land a frame before the message itself.
  if (sent !== null && transitionRef.current) transitionRef.current.sentKey ??= sent;
  // Only the render still sees the old rows in the DOM.
  if ((folding || starting || toggling || sent !== null) && !transitionRef.current && listRef.current && ghostRef.current && scrollRef.current) {
    if (!window.matchMedia('(prefers-reduced-motion: reduce)').matches) {
      transitionRef.current = captureRows({
        sentKey: sent,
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
    const transition = transitionRef.current;
    const list = listRef.current;
    const scroller = scrollRef.current;
    if (!transition || !list || !scroller) return;

    for (const slide of slides.current) slide.cancel();
    const bottom = settleOverlayScroll(scroller);
    if (transition.following) scroller.scrollTop = bottom;

    const view = scroller.getBoundingClientRect();
    const elapsed = performance.now() - transition.startedAt;
    const targets = itemsOf(list, committed.current.keys).map(([key, el]) => ({ key, el, rect: el.getBoundingClientRect() }));
    const rise = Math.max(SENT_RISE_PX, listShift(transition, targets));
    const sentIndex = targets.findIndex(({ key }) => key === transition.sentKey);
    const framesFor = ({ key, rect }: Target, index: number): Keyframe[] | null => {
      if (sentIndex === -1 || index < sentIndex) return itemFrames(transition, key, rect.top);
      if (index === sentIndex) return enterFrames(Math.min(rise, view.bottom - rect.top));
      const old = transition.tops.get(key);
      return old?.visible && old.top >= rect.top ? itemFrames(transition, key, rect.top) : AFTER_SENT_FRAMES;
    };
    slides.current = targets.flatMap((target, index) => {
      const { el, rect } = target;
      if (rect.bottom <= view.top || rect.top >= view.bottom) return [];
      const frames = framesFor(target, index);
      if (!frames) return [];
      const slide = el.animate(frames, { duration: SLIDE_MS, easing: EASING });
      slide.currentTime = elapsed;
      return [slide];
    });

    const sentTarget = targets[sentIndex];
    if (sentTarget && !transition.grown) {
      transition.grown = true;
      growSent(sentTarget.el);
    }

    if (!ghostRef.current) return;
    for (const node of transition.ghosts.splice(0)) {
      ghostRef.current.append(node);
      node.animate([{ opacity: node.style.opacity || 1 }, { opacity: 0 }], { duration: GHOST_MS, fill: 'forwards' }).onfinish = () => node.remove();
    }
  };

  React.useLayoutEffect(() => {
    committed.current = { live, keys, sentKey, foldCount, openTurns };
    if (!transitionRef.current) return;
    place();
    cancelAnimationFrame(frame.current);
    // The list measures new rows and reacts to the scroll over the next two frames, so positions settle only then.
    frame.current = requestAnimationFrame(() => {
      place();
      frame.current = requestAnimationFrame(() => {
        place();
        transitionRef.current = null;
      });
    });
  });

  React.useEffect(
    () => () => {
      cancelAnimationFrame(frame.current);
      transitionRef.current = null;
    },
    []
  );
};
