export const isTileWatching = (el: HTMLElement | null, active: boolean): boolean => {
  const rect = el?.getBoundingClientRect();
  let inView = false;
  if (rect && rect.width > 0 && rect.height > 0) {
    const visW = Math.min(rect.right, window.innerWidth) - Math.max(rect.left, 0);
    const visH = Math.min(rect.bottom, window.innerHeight) - Math.max(rect.top, 0);
    const visArea = Math.max(0, visW) * Math.max(0, visH);
    inView = visArea / (rect.width * rect.height) >= 0.5;
  }
  const onScreen = !document.hidden && document.hasFocus();
  return active && inView && onScreen;
};
