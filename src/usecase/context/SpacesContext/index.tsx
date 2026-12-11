import type { SpacesContextValue, SpacesProviderProps } from './types';

import React from 'react';

import { useSpaces } from '~/usecase/hooks/useSpaces';

const SpacesContext = React.createContext<SpacesContextValue | null>(null);

export const SpacesProvider = ({ children }: SpacesProviderProps) => {
  const value = useSpaces();
  return <SpacesContext.Provider value={value}>{children}</SpacesContext.Provider>;
};

export const useSpacesContext = () => {
  const context = React.useContext(SpacesContext);
  if (!context) throw new Error('useSpacesContext must be used inside SpacesProvider');
  return context;
};
