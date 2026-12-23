import React from 'react';
import { getCurrentWindow } from '@tauri-apps/api/window';

const INTERACTIVE = 'button, input, textarea, a, [role="tab"], [data-no-drag]';

export const useWindowDrag = () => {
  React.useEffect(() => {
    const win = getCurrentWindow();
    let stopWaiting = () => {};

    const startDrag = (e: MouseEvent) => {
      if (e.button !== 0 || !(e.target instanceof Element)) return;
      if (!e.target.closest('[data-window-drag]') || e.target.closest(INTERACTIVE)) return;
      if (e.detail === 2) {
        void win.toggleMaximize();
        return;
      }

      const dragOnMove = () => {
        stopWaiting();
        void win.startDragging();
      };
      stopWaiting = () => {
        window.removeEventListener('mousemove', dragOnMove);
        window.removeEventListener('mouseup', stopWaiting);
      };
      window.addEventListener('mousemove', dragOnMove);
      window.addEventListener('mouseup', stopWaiting);
    };

    window.addEventListener('mousedown', startDrag);
    return () => {
      stopWaiting();
      window.removeEventListener('mousedown', startDrag);
    };
  }, []);
};
