import type { UsageProvider } from '~/domain/interfaces/usage.interface';

export const CELL = 20;
export const MAJOR = 80;
export const BASE_FONT = 12;
export const FONT_STEP = 12;

export const ZOOM_MIN = 0.25;
export const ZOOM_MAX = 3;
export const MAX_ZOOM_KEY = 'maxZoom';
export const MAX_ZOOM_FLOOR = 0.8;
export const RUBBER_K = 400;
export const SNAP_DELAY = 60;
export const SETTLE_DELAY = 160;
export const INDICATOR_MS = 1200;
export const MAX_ZOOM_DELTA = 25;

export const TILE_WIDTH = 640;
export const TILE_HEIGHT = 400;
export const NOTE_WIDTH = 280;
export const NOTE_HEIGHT = 240;
export const CHAT_WIDTH = 640;
export const CHAT_HEIGHT = 520;
export const TILE_HEADER = 28;
export const TOOLBAR_HEIGHT = 40;
export const SHELL_CHROME_Y = 38;
export const TILE_MIN_WIDTH = 200;
export const TILE_MIN_HEIGHT = 120;
export const TILE_GAP = 6;
export const SNAP_PX = 8;

export const FRAME_WIDTH = 400;
export const FRAME_HEIGHT = 300;
export const NEW_PROJECT_SIZING_KEY = 'newProjectSizing';
export const NEW_PROJECT_WIDTH_KEY = 'newProjectWidth';
export const NEW_PROJECT_HEIGHT_KEY = 'newProjectHeight';
// room for a 2x2 grid of default terminals
export const NEW_PROJECT_WIDTH_DEFAULT = 1400;
export const NEW_PROJECT_HEIGHT_DEFAULT = 900;
export const NEW_PROJECT_WIDTH_MIN = 400;
export const NEW_PROJECT_WIDTH_MAX = 3000;
export const NEW_PROJECT_HEIGHT_MIN = 300;
export const NEW_PROJECT_HEIGHT_MAX = 2000;
export const FRAME_MIN_WIDTH = 120;
export const FRAME_MIN_HEIGHT = 80;
export const FRAME_COLOR = '#6b7280';
export const FRAME_PAD_KEY = 'framePad';
export const FRAME_PAD_MAX = 64;
export const FRAME_PAD_DEFAULT = CELL;
export const FRAME_BAR_SPACE = 28;
export const REORDER_MODE_KEY = 'reorderMode';
export const STATUS_BAR_USAGE_KEY = 'statusBarUsage';
export const STATUS_BAR_MEMORY_KEY = 'statusBarMemory';
export const CHAT_COPY_ON_SELECT_KEY = 'chatCopyOnSelect';
export const IDLE_COMPACTION_KEY = 'claudeIdleCompaction';
export const PREVIEW_TABS_KEY = 'previewTabs';
export const USAGE_PROVIDERS: UsageProvider[] = ['claude', 'codex', 'antigravity'];

export const CULL_MARGIN = 400;
export const MIN_LIVE_WIDTH = 260;
