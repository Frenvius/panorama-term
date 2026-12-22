import React from 'react';
import Canvas from '~/components/Canvas';
import ProjectView from '~/components/ProjectView';
import Tooltip from '~/components/commons/Tooltip';
import Titlebar from '~/components/commons/Titlebar';
import StatusBar from '~/components/commons/StatusBar';
import { useSpacesContext } from '~/usecase/context/SpacesContext';
import { useBackgroundNotify } from '~/components/commons/Notifications/backgroundWatch';
import { useBackgroundChatNotify } from '~/components/commons/Notifications/chatBackgroundWatch';
import { useRemoteUpdate } from '~/usecase/hooks/useUpdater';
import { useRemoteChangesElsewhere } from '~/usecase/hooks/useRemoteTiles';
import { useClosedTileCleanup } from '~/usecase/hooks/useClosedTileCleanup';
import { useRemoteAccountEvents } from '~/usecase/hooks/useRemoteAccountEvents';

const App = () => {
  const { spaceKey, activeSpaceId, activeSpaceMode } = useSpacesContext();

  useBackgroundNotify();
  useBackgroundChatNotify();
  useClosedTileCleanup();
  useRemoteUpdate();
  useRemoteAccountEvents();
  useRemoteChangesElsewhere(activeSpaceId);

  React.useEffect(() => {
    const blockBrowserFind = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && !e.altKey && e.key.toLowerCase() === 'f' && !e.defaultPrevented) {
        e.preventDefault();
      }
    };
    window.addEventListener('keydown', blockBrowserFind);
    return () => window.removeEventListener('keydown', blockBrowserFind);
  }, []);

  return (
    <>
      <Titlebar />
      {activeSpaceId && (activeSpaceMode === 'focus' ? <ProjectView key={spaceKey} /> : <Canvas key={spaceKey} />)}
      <StatusBar />
      <Tooltip />
    </>
  );
};

export default App;
