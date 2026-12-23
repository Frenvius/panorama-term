export type DockSide = 'left' | 'right';

export type PanelId = 'projects' | 'notes' | 'files' | 'git' | 'docker';

export interface DockLayout {
  left: PanelId[];
  right: PanelId[];
  hidden: PanelId[];
  active: { left: PanelId | null; right: PanelId | null };
}
