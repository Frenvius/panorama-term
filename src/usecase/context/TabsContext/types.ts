import React from 'react';

import { useTabs } from '~/usecase/hooks/useTabs';

export type TabsContextValue = ReturnType<typeof useTabs>;

export interface TabsProviderProps {
  children: React.ReactNode;
}