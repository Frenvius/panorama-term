import React from 'react';

import styles from './styles.module.scss';

interface CollapseProps {
  open: boolean;
  children: React.ReactNode;
}

const DURATION_MS = 180;
const EASING = 'cubic-bezier(0.2, 0, 0, 1)';

const Collapse = ({ open, children }: CollapseProps) => {
  const [rendered, setRendered] = React.useState(open);
  const animationRef = React.useRef<Animation | null>(null);
  const shownRef = React.useRef(open);
  const ref = React.useRef<HTMLDivElement | null>(null);

  if (open && !rendered) setRendered(true);

  // Only a toggle animates: rows that mount already open while scrolling must keep their full height.
  React.useLayoutEffect(() => {
    const el = ref.current;
    if (!el || shownRef.current === open) return;
    shownRef.current = open;

    const interrupted = animationRef.current;
    const opacity = interrupted ? Number(getComputedStyle(el).opacity) : open ? 0 : 1;
    const height = interrupted || !open ? el.offsetHeight : 0;
    interrupted?.cancel();

    const settle = () => {
      animationRef.current = null;
      el.style.overflow = '';
      if (!open) setRendered(false);
    };

    if (window.matchMedia('(prefers-reduced-motion: reduce)').matches) {
      settle();
      return;
    }

    el.style.overflow = 'hidden';
    const animation = el.animate(
      [
        { height: `${height}px`, opacity },
        { height: `${open ? el.offsetHeight : 0}px`, opacity: open ? 1 : 0 }
      ],
      { duration: DURATION_MS, easing: EASING, fill: open ? 'none' : 'forwards' }
    );
    animation.onfinish = settle;
    animationRef.current = animation;
  }, [open]);

  if (!rendered) return null;

  return (
    <div ref={ref} className={styles.collapse}>
      {children}
    </div>
  );
};

export default Collapse;
