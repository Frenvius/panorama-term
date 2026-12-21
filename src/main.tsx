import { createRoot } from 'react-dom/client';
import { getCurrentWindow } from '@tauri-apps/api/window';

import App from '~/App';
import { initTheme, usesPluginTheme } from '~/usecase/util/theme';
import { initFonts, usesPluginFont } from '~/usecase/util/fonts';
import { initPrefs } from '~/usecase/util/prefs';
import { hydrateAlerts } from '~/usecase/util/alerts';
import { loadHackFont } from '~/usecase/util/fontUtils';
import { initSettings } from '~/adapter/settings/settings.client';
import { initPlugins } from '~/usecase/service/plugins.service';
import { reportUiError } from '~/usecase/util/uiErrors';
import { capDevPerformanceBuffer } from '~/usecase/util/devPerformanceBuffer';
import CrashNotice from '~/components/commons/CrashNotice';
import ErrorBoundary from '~/components/commons/ErrorBoundary';
import NotificationOverlay from '~/components/commons/Notifications';
import { SpacesProvider } from '~/usecase/context/SpacesContext';
import { initSidecar } from '~/adapter/pty/sidecar.client';

import '@fontsource/jetbrains-mono/400.css';
import '@fontsource/jetbrains-mono/400-italic.css';
import '@fontsource/jetbrains-mono/700.css';
import '~/styles/global.scss';

const root = () =>
  createRoot(document.getElementById('root')!, {
    onCaughtError: reportUiError('caught'),
    onUncaughtError: reportUiError('uncaught')
  });

const reloadApp = () => location.reload();

const appCrash = () => <CrashNotice title="Panorama hit an error" action="Reload" onAction={reloadApp} />;

const mountApp = () =>
  root().render(
    <ErrorBoundary fallback={appCrash}>
      <SpacesProvider>
        <App />
      </SpacesProvider>
    </ErrorBoundary>
  );

const mountOverlay = () => {
  document.documentElement.style.background = 'transparent';
  document.body.style.background = 'transparent';
  root().render(<NotificationOverlay />);
};

const isOverlay = getCurrentWindow().label === 'notif';

const blockNativeMenu = (e: MouseEvent) => e.preventDefault();
window.addEventListener('contextmenu', blockNativeMenu, true);

capDevPerformanceBuffer();
void loadHackFont();
const boot = async (): Promise<void> => {
  await Promise.all([initSettings().catch(() => {}), initSidecar()]);
  const plugins = initPlugins();
  if (usesPluginTheme() || usesPluginFont()) await plugins;
  if (!isOverlay) {
    await initPrefs().catch(() => {});
    hydrateAlerts();
  }
  initTheme();
  const fonts = initFonts();
  if (usesPluginFont()) await fonts;
  if (isOverlay) mountOverlay();
  else mountApp();
};

void boot();
