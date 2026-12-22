import React from 'react';

const OFFSET_PX = 16;
const TIMING: KeyframeAnimationOptions = { duration: 200, easing: 'cubic-bezier(0.2, 0, 0, 1)' };

export const useSwitchAnimation = <T extends HTMLElement>(activeId: string | null, index: number) => {
  const ref = React.useRef<T>(null);
  const previous = React.useRef({ activeId, index });

  React.useLayoutEffect(() => {
    const from = previous.current;
    previous.current = { activeId, index };
    if (!ref.current || !activeId || from.activeId === activeId) return;
    if (window.matchMedia('(prefers-reduced-motion: reduce)').matches) return;

    const offset = index < from.index ? -OFFSET_PX : OFFSET_PX;
    const animation = ref.current.animate(
      [
        { opacity: 0, transform: `translateX(${offset}px)` },
        { opacity: 1, transform: 'none' }
      ],
      TIMING
    );
    return () => animation.cancel();
  }, [activeId, index]);

  return ref;
};
