import type { TabsContextValue, TabsProviderProps } from './types';

import React from 'react';

import { useTabs } from '~/usecase/hooks/useTabs';

const TabsContext = React.createContext<TabsContextValue | null>(null);

export const TabsProvider = ({ children }: TabsProviderProps) => {
  const value = useTabs();
  return <TabsContext.Provider value={value}>{children}</TabsContext.Provider>;
};

export const useTabsContext = () => {
  const context = React.useContext(TabsContext);
  if (!context) throw new Error('useTabsContext must be used inside TabsProvider');
  return context;
};