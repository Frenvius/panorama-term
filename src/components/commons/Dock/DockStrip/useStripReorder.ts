import React from 'react';

const DRAG_THRESHOLD_PX = 4;
const SETTLE_MS = 160;

interface StripReorderOpts {
  count: number;
  onReorder: (from: number, to: number) => void;
}

interface Press {
  from: number;
  pitch: number;
  startX: number;
  pointerId: number;
}

interface StripDrag {
  from: number;
  to: number;
  pitch: number;
  offset: number;
  settling: boolean;
}

const clamp = (value: number, min: number, max: number) => Math.max(min, Math.min(max, value));

export const useStripReorder = ({ count, onReorder }: StripReorderOpts) => {
  const [drag, setDrag] = React.useState<StripDrag | null>(null);
  const press = React.useRef<Press | null>(null);
  const suppressClick = React.useRef(false);
  const settleTimer = React.useRef<ReturnType<typeof setTimeout> | null>(null);

  React.useEffect(() => () => {
    if (settleTimer.current) clearTimeout(settleTimer.current);
  }, []);

  const isDragging = drag !== null && !drag.settling;

  React.useEffect(() => {
    if (!isDragging) return;
    const cancelOnEscape = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return;
      e.preventDefault();
      e.stopPropagation();
      press.current = null;
      setDrag(null);
    };
    window.addEventListener('keydown', cancelOnEscape, true);
    return () => window.removeEventListener('keydown', cancelOnEscape, true);
  }, [isDragging]);

  const startPress = (e: React.PointerEvent<HTMLElement>) => {
    if (e.button !== 0 || settleTimer.current) return;
    suppressClick.current = false;
    const tabs = Array.from(e.currentTarget.querySelectorAll<HTMLElement>(':scope > button'));
    const from = tabs.findIndex((tab) => tab.contains(e.target as Node));
    if (from < 0 || tabs.length < 2) return;
    press.current = {
      from,
      pitch: tabs[1].getBoundingClientRect().left - tabs[0].getBoundingClientRect().left,
      startX: e.clientX,
      pointerId: e.pointerId
    };
  };

  const moveDrag = (e: React.PointerEvent<HTMLElement>) => {
    const current = press.current;
    if (!current || e.pointerId !== current.pointerId) return;
    const delta = e.clientX - current.startX;
    if (!drag) {
      if (Math.abs(delta) < DRAG_THRESHOLD_PX) return;
      suppressClick.current = true;
      e.currentTarget.setPointerCapture(e.pointerId);
    }
    const { from, pitch } = current;
    const offset = clamp(delta, -from * pitch, (count - 1 - from) * pitch);
    setDrag({ from, to: from + Math.round(offset / pitch), pitch, offset, settling: false });
  };

  const endDrag = (e: React.PointerEvent<HTMLElement>) => {
    if (e.pointerId !== press.current?.pointerId) return;
    press.current = null;
    if (!drag) return;
    const { from, to, pitch } = drag;
    setDrag({ ...drag, offset: (to - from) * pitch, settling: true });
    settleTimer.current = setTimeout(() => {
      settleTimer.current = null;
      setDrag(null);
      if (to !== from) onReorder(from, to);
    }, SETTLE_MS);
  };

  const cancelDrag = () => {
    if (!press.current) return;
    press.current = null;
    setDrag(null);
  };

  const swallowDragClick = (e: React.MouseEvent) => {
    if (!suppressClick.current) return;
    suppressClick.current = false;
    e.stopPropagation();
  };

  const slotShift = (index: number): number => {
    if (!drag) return 0;
    if (index === drag.from) return drag.offset / drag.pitch;
    if (index > drag.from && index <= drag.to) return -1;
    if (index < drag.from && index >= drag.to) return 1;
    return 0;
  };

  return {
    drag,
    slotShift,
    stripHandlers: {
      onPointerDown: startPress,
      onPointerMove: moveDrag,
      onPointerUp: endDrag,
      onPointerCancel: cancelDrag,
      onLostPointerCapture: cancelDrag,
      onClickCapture: swallowDragClick
    }
  };
};
