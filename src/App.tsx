import React from 'react';
import Canvas from '~/components/Canvas';
import ProjectView from '~/components/ProjectView';
import Tooltip from '~/components/commons/Tooltip';
import StatusBar from '~/components/commons/StatusBar';
import Settings from '~/components/commons/Settings';
import WindowControls from '~/components/commons/WindowControls';
import { onSettingsRequest, type SettingsSection } from '~/usecase/util/settingsNav';
import { useSpacesContext } from '~/usecase/context/SpacesContext';
import { useBackgroundNotify } from '~/components/commons/Notifications/backgroundWatch';
import { useBackgroundChatNotify } from '~/components/commons/Notifications/chatBackgroundWatch';
import { useRemoteUpdate } from '~/usecase/hooks/useUpdater';
import { useRemoteChangesElsewhere } from '~/usecase/hooks/useRemoteTiles';
import { useClosedTileCleanup } from '~/usecase/hooks/useClosedTileCleanup';
import { useRemoteAccountEvents } from '~/usecase/hooks/useRemoteAccountEvents';

const App = () => {
  const { spaceKey, activeSpaceId, activeSpaceMode } = useSpacesContext();
  const [settingsSection, setSettingsSection] = React.useState<SettingsSection | null>(null);

  useBackgroundNotify();
  useBackgroundChatNotify();
  useClosedTileCleanup();
  useRemoteUpdate();
  useRemoteAccountEvents();
  useRemoteChangesElsewhere(activeSpaceId);

  React.useEffect(() => onSettingsRequest(setSettingsSection), []);

  React.useEffect(() => {
    const blockBrowserFind = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && !e.altKey && e.key.toLowerCase() === 'f' && !e.defaultPrevented) {
        e.preventDefault();
      }
    };
    window.addEventListener('keydown', blockBrowserFind);
    return () => window.removeEventListener('keydown', blockBrowserFind);
  }, []);

  const closeSettings = () => setSettingsSection(null);

  return (
    <>
      <WindowControls />
      {activeSpaceId && (activeSpaceMode === 'focus' ? <ProjectView key={spaceKey} /> : <Canvas key={spaceKey} />)}
      <StatusBar />
      {settingsSection && <Settings key={settingsSection} initialSection={settingsSection} onClose={closeSettings} />}
      <Tooltip />
    </>
  );
};

export default App;
