import React from 'react';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { X, Copy, Minus, Square, GripVertical } from 'lucide-react';

import { IS_MAC } from '~/usecase/util/platform';
import { useWindowDrag } from '~/usecase/hooks/useWindowDrag';
import { flushPendingSaves } from '~/usecase/util/pendingSaves';
import { toggleFullscreen } from '~/usecase/util/windowActions';

import styles from './styles.module.scss';

const win = getCurrentWindow();

const CONTROLS_WIDTH = '96px';
const TRAFFIC_LIGHTS_WIDTH = '68px';

const WindowControls = () => {
  const [maximized, setMaximized] = React.useState(false);
  const [isFullscreen, setIsFullscreen] = React.useState(false);

  useWindowDrag();

  React.useEffect(() => {
    let unlisten: (() => void) | undefined;
    const sync = async () => {
      setMaximized(await win.isMaximized());
      setIsFullscreen(await win.isFullscreen());
    };
    void sync();
    void win.onResized(sync).then((fn) => (unlisten = fn));
    return () => unlisten?.();
  }, []);

  React.useLayoutEffect(() => {
    const root = document.documentElement;
    root.style.setProperty('--window-controls-left', IS_MAC && !isFullscreen ? TRAFFIC_LIGHTS_WIDTH : '0px');
    root.style.setProperty('--window-controls-right', IS_MAC ? '0px' : CONTROLS_WIDTH);
  }, [isFullscreen]);

  React.useEffect(() => {
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key !== 'F11') return;
      e.preventDefault();
      void toggleFullscreen();
    };
    window.addEventListener('keydown', handleKeyDown);
    return () => window.removeEventListener('keydown', handleKeyDown);
  }, []);

  React.useEffect(() => {
    let unlisten: (() => void) | undefined;
    void win.onCloseRequested(flushPendingSaves).then((fn) => (unlisten = fn));
    return () => unlisten?.();
  }, []);

  const minimize = () => void win.minimize();
  const restoreOrMaximize = () => void (isFullscreen ? toggleFullscreen() : win.toggleMaximize());
  const close = async () => {
    await flushPendingSaves();
    await win.close();
  };

  return (
    <>
      <div className={styles.strip} data-window-drag />
      {!IS_MAC && (
        <div className={styles.controls} data-window-drag>
          <GripVertical size={12} strokeWidth={1.75} className={styles.grip} />
          <button type="button" className={styles.btn} onClick={minimize} aria-label="Minimize">
            <Minus size={14} strokeWidth={1.75} />
          </button>
          <button
            type="button"
            className={styles.btn}
            onClick={restoreOrMaximize}
            aria-label={maximized || isFullscreen ? 'Restore' : 'Maximize'}
          >
            {maximized || isFullscreen ? <Copy size={12} strokeWidth={1.75} /> : <Square size={11} strokeWidth={1.75} />}
          </button>
          <button type="button" className={`${styles.btn} ${styles.close}`} onClick={close} aria-label="Close">
            <X size={14} strokeWidth={1.75} />
          </button>
        </div>
      )}
    </>
  );
};

export default WindowControls;
