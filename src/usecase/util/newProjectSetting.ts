import type { ProjectSizing } from '~/usecase/util/projects';

import { getSetting } from '~/adapter/settings/settings.client';
import {
  NEW_PROJECT_WIDTH_KEY,
  NEW_PROJECT_HEIGHT_KEY,
  NEW_PROJECT_SIZING_KEY,
  NEW_PROJECT_WIDTH_DEFAULT,
  NEW_PROJECT_HEIGHT_DEFAULT
} from '~/usecase/util/constants';

export type NewProjectSizing = 'match' | 'fixed';

export const getNewProjectSizing = (): NewProjectSizing =>
  getSetting<unknown>(NEW_PROJECT_SIZING_KEY, 'match') === 'fixed' ? 'fixed' : 'match';

export const currentProjectSizing = (): ProjectSizing => ({
  match: getNewProjectSizing() === 'match',
  width: getSetting(NEW_PROJECT_WIDTH_KEY, NEW_PROJECT_WIDTH_DEFAULT),
  height: getSetting(NEW_PROJECT_HEIGHT_KEY, NEW_PROJECT_HEIGHT_DEFAULT)
});
