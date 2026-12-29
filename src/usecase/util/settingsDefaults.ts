import { setSetting } from '~/adapter/settings/settings.client';
import { setTabScope } from '~/usecase/util/tabScope';
import { saveRemoteControl } from '~/usecase/util/remoteControl';
import { KEYBINDINGS, resetBinding } from '~/usecase/util/keybindings';
import { DEFAULT_FONT, setFontChoice } from '~/usecase/util/fonts';
import { setChatWidth } from '~/usecase/util/chatWidth';
import { setChatAppearance } from '~/usecase/util/chatAppearance';
import { setTasksOpen, setTasksLink, setTasksAuto, setTasksDetail } from '~/usecase/util/bgTasks';
import { setNotifToasts, setNotifPlacement, setNotifHideOverFullscreen } from '~/usecase/util/notifPlacement';
import { TERMINAL_TARGET_KEY } from '~/usecase/util/terminalTarget';
import { setMinimapCorner, setMinimapPinned } from '~/usecase/util/minimap';
import { setCanvasSidebarMode } from '~/usecase/util/canvasSidebars';
import { HEADER_PARTS_KEY, HEADER_PARTS_EVENT } from '~/usecase/util/headerParts';
import { AGENT_PROVIDERS_KEY, getSeenProviders } from '~/usecase/util/agentProviders';
import { BUILTIN_THEME, setThemeChoice, setThemePref } from '~/usecase/util/theme';
import { orchSettingsActions } from '~/usecase/hooks/useOrchSettings';
import { setMemoryVisible } from '~/usecase/hooks/useMemoryVisible';
import { setUsageProviders } from '~/usecase/hooks/useUsageProviders';
import { NEW_PROJECT_SIZING_KEY, NEW_PROJECT_WIDTH_KEY, NEW_PROJECT_HEIGHT_KEY, NEW_PROJECT_WIDTH_DEFAULT, NEW_PROJECT_HEIGHT_DEFAULT } from '~/usecase/util/constants';
import { MAX_ZOOM_KEY, FRAME_PAD_KEY, FRAME_PAD_DEFAULT, REORDER_MODE_KEY, USAGE_PROVIDERS, IDLE_COMPACTION_KEY } from '~/usecase/util/constants';

export const resetCanvas = (): void => {
  setTabScope('project');
  void setSetting(MAX_ZOOM_KEY, 1);
  void setSetting(REORDER_MODE_KEY, 'default');
  void setSetting(FRAME_PAD_KEY, FRAME_PAD_DEFAULT);
  void setSetting(NEW_PROJECT_SIZING_KEY, 'match');
  void setSetting(NEW_PROJECT_WIDTH_KEY, NEW_PROJECT_WIDTH_DEFAULT);
  void setSetting(NEW_PROJECT_HEIGHT_KEY, NEW_PROJECT_HEIGHT_DEFAULT);
  setMinimapPinned(false);
  setMinimapCorner('bottom-right');
  setCanvasSidebarMode('overlay');
};

export const resetAppearance = (): void => {
  setThemePref('system');
  setThemeChoice('dark', BUILTIN_THEME);
  setThemeChoice('light', BUILTIN_THEME);
  void setFontChoice('ui', DEFAULT_FONT);
  void setFontChoice('code', DEFAULT_FONT);
  void setSetting(HEADER_PARTS_KEY, {});
  window.dispatchEvent(new Event(HEADER_PARTS_EVENT));
};

export const resetTerminal = (): void => {
  void setSetting(TERMINAL_TARGET_KEY, 'auto');
  void setFontChoice('terminal', DEFAULT_FONT);
};

export const resetNotifications = (): void => {
  setNotifToasts(true);
  setNotifHideOverFullscreen(true);
  setNotifPlacement({ corner: 'bottom-right', monitor: null });
};

export const resetAgents = (): void => {
  void setSetting(AGENT_PROVIDERS_KEY, { seen: getSeenProviders(), hidden: [] });
  void setSetting(IDLE_COMPACTION_KEY, true);
  saveRemoteControl(true).catch((error) => console.error('Could not reset Remote Control', error));
  setTasksOpen('inline');
  setTasksLink('dashed');
  setTasksAuto(false);
  setTasksDetail('normal');
  setUsageProviders(USAGE_PROVIDERS);
  setMemoryVisible(true);
  setChatAppearance('chat');
  setChatWidth('centered');
};

export const resetOrchestration = (): void => {
  void orchSettingsActions.updateSettings({ showWorkerTiles: false, orchestrateHint: 'suggest', deleteArchivedAfterDays: null });
};

export const resetAiActions = (): void => {
  void orchSettingsActions.updateSettings({ aiActions: { default: { provider: 'claude', model: 'haiku' }, overrides: {} } });
};

export const resetShortcuts = (): void => {
  for (const kb of KEYBINDINGS) void resetBinding(kb.id);
};

export const RESET_DESCRIPTIONS: Partial<Record<string, string>> = {
  canvas: 'Tab scope, maximum zoom, layout mode, gap, new project size, minimap visibility and corner, sidebar placement.',
  appearance: 'Theme mode, dark and light theme, interface and code fonts, tile header parts.',
  terminal: 'Default shell and terminal font.',
  notifications: 'Toasts on, hidden over fullscreen apps, toast corner and display monitor.',
  agents: 'Model provider visibility list, status bar usage and memory, chat transcript style and width, idle compaction, Remote Control and background tasks.',
  orchestration: 'Worker tile visibility, orchestrate hint, and archive retention. Role chains are not changed.',
  aiActions: 'Default provider and model, and all action overrides.',
  shortcuts: 'All keyboard shortcuts back to their defaults.'
};
