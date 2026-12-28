import type { BackgroundShell, CatalogModel, Subagent } from './pty.interface';

export interface PromptBarSuggestion {
  id: string;
  display: string;
  color?: string;
  subtext?: string;
  takesArg?: boolean;
  icon: 'cmd' | 'model' | 'effort' | 'file' | 'dir';
}

export interface PromptBarEffortOption {
  id: string;
  label: string;
  description?: string;
  color?: string;
}

export interface PromptBarPermissionOption {
  value: string;
  label: string;
}

export interface PromptBarAccountOption {
  id: string;
  label: string;
  isDefault?: boolean;
}

export interface PromptBarPickerModel {
  id: string | null;
  label: string;
  older?: boolean;
}

export interface PromptBarPickerProvider {
  provider: string;
  label: string;
  models: PromptBarPickerModel[];
}

export interface PromptBarModelPicker {
  providers: PromptBarPickerProvider[];
  favorites: string[];
  selectedProvider: string;
  selectedModel: string | null;
  fast?: boolean;
  fastAvailable?: boolean;
  onToggleFast?: () => void;
  pickModel: (provider: string, modelId: string | null) => void;
  toggleFavorite: (key: string) => void;
  refreshModels: () => Promise<void>;
}

export interface PromptBarSuggestFetchers {
  slash?: (query: string) => PromptBarSuggestion[];
  model?: (query: string) => PromptBarSuggestion[];
  effort?: (query: string) => PromptBarSuggestion[];
  arg?: (query: string, command: string) => PromptBarSuggestion[];
  file?: (query: string) => PromptBarSuggestion[] | Promise<PromptBarSuggestion[]>;
}

export interface PromptBarOverlay {
  gridRows: number;
  inputTop: number | null;
}

export interface PromptBarTurnUsage {
  input: number;
  output: number;
  cacheRead: number;
  cacheWrite: number;
}

export interface PromptBarContextDetail {
  turns: number;
  usedTokens: number;
  compactions: number;
  compacting: boolean;
  windowTokens: number | null;
  lastTurn: PromptBarTurnUsage | null;
}

export interface PromptBarState {
  placeholder?: string;
  hint?: string;
  sendingCount?: number;
  queued?: number;
  ghost?: string;
  hidden?: boolean;
  restoreAvailable?: boolean;
  hideActive?: boolean;
  tabToBar?: boolean;
  restoreOnEscape?: boolean;
  suggestInline?: boolean;
  overlay?: PromptBarOverlay;
  draftKey?: string | null;
  draftShared?: boolean;
  historyKey?: string;
  argCommands?: Record<string, string[]>;
  suggest?: PromptBarSuggestFetchers;
  mentionCwd?: string;
  effortOptions?: PromptBarEffortOption[];
  currentEffort?: string;
  modelButtonLabel?: string;
  modelCatalog?: CatalogModel[];
  currentModelId?: string;
  modelPicker?: PromptBarModelPicker;
  permissionOptions?: PromptBarPermissionOption[];
  currentPermission?: string;
  statusMode?: string;
  statusModel?: { label: string; context?: string };
  statusFocus?: boolean;
  subagents?: Subagent[];
  viewingSubagent?: string;
  shells?: BackgroundShell[];
  taskCount?: number;
  progress?: number;
  contextTokens?: number;
  costUsd?: number | null;
  contextDetail?: PromptBarContextDetail;
  accounts?: PromptBarAccountOption[];
  currentAccount?: string | null;
  extrasVisible?: boolean;
}

export interface PromptBarActions {
  submit?: (text: string, images: string[]) => Promise<void> | void;
  compact?: () => void;
  escape?: () => boolean;
  rewind?: () => boolean;
  sigint?: () => void;
  cyclePermission?: () => void;
  focusOutside?: () => void;
  hideToggle?: () => void;
  restore?: () => void;
  setModel?: (id: string) => void;
  setFast?: () => void;
  setEffort?: (id: string) => void;
  setPermissionMode?: (mode: string) => void;
  setAccount?: (id: string) => void;
  viewSubagent?: (id: string) => void;
  modelSubmitOverride?: (id: string) => void;
  openTasks?: () => boolean;
  onShiftPx?: (px: number) => void;
}

export interface PromptBarSource {
  identity: { tileId: string; kind: string };
  state: PromptBarState;
  actions: PromptBarActions;
}