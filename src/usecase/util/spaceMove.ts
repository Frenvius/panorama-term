import type { ProjectPanelState, ProjectViewState } from '~/domain/interfaces/projectView.interface';

import { removeTileFromPanelState } from '~/usecase/util/projectLayout';

export const stripTileFromProjectView = (
  projectView: ProjectViewState | undefined,
  tileId: string
): ProjectViewState | undefined => {
  if (!projectView) return undefined;
  const byProject: Record<string, ProjectPanelState> = {};
  for (const [projectId, panel] of Object.entries(projectView.byProject)) {
    byProject[projectId] = removeTileFromPanelState(panel, tileId);
  }
  return { ...projectView, byProject };
};
