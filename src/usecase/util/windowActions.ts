import { getCurrentWindow } from '@tauri-apps/api/window';

import { IS_MAC } from '~/usecase/util/platform';

let restoreMaximized = false;

export const toggleFullscreen = async (): Promise<void> => {
  const win = getCurrentWindow();
  const isFullscreen = await win.isFullscreen();
  // a frameless window still flagged maximized gets clipped to the work area in fullscreen on Windows
  if (!isFullscreen && !IS_MAC && (await win.isMaximized())) {
    restoreMaximized = true;
    await win.unmaximize();
  }
  await win.setFullscreen(!isFullscreen);
  if (isFullscreen && restoreMaximized) {
    restoreMaximized = false;
    await win.maximize();
  }
};
