import React from 'react';

import { chatShift } from '~/usecase/util/chatShift';
import { onCenterSlide, isCenterSliding, readCenterSlide } from '~/usecase/util/centerSlide';

export const useWindowCenterShift = (ref: React.RefObject<HTMLElement | null>, enabled: boolean): void => {
  const measure = React.useCallback(() => {
    const el = ref.current;
    if (!el) return;
    const shift = enabled ? chatShift(el.getBoundingClientRect(), window.innerWidth, readCenterSlide()) : 0;
    el.style.setProperty('--chat-shift', `${shift}px`);
  }, [ref, enabled]);

  React.useLayoutEffect(measure);

  React.useEffect(() => {
    const el = ref.current;
    if (!el || !enabled) return;
    let frame = 0;
    const follow = () => {
      cancelAnimationFrame(frame);
      measure();
      if (isCenterSliding()) frame = requestAnimationFrame(follow);
    };
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    const stopFollowing = onCenterSlide(follow);
    return () => {
      stopFollowing();
      observer.disconnect();
      cancelAnimationFrame(frame);
    };
  }, [ref, enabled, measure]);
};
