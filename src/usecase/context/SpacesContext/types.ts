import React from 'react';

import { useSpaces } from '~/usecase/hooks/useSpaces';

export type SpacesContextValue = ReturnType<typeof useSpaces>;

export interface SpacesProviderProps {
  children: React.ReactNode;
}
