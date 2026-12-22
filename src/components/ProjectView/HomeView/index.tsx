import type { ChatAgentSelection } from '~/domain/interfaces/chatSession.interface';
import type { ContextMenuEntry } from '~/components/commons/ContextMenu';
import type { PromptEditorController } from '~/usecase/hooks/usePromptEditor';

import React from 'react';
import { ChevronDown, FolderPlus, LayoutGrid, SquareTerminal } from 'lucide-react';

import styles from './styles.module.scss';
import PromptBar from '~/components/commons/PromptBar';
import ScrollArea from '~/components/commons/ScrollArea';
import ContextMenu from '~/components/commons/ContextMenu';
import { useChatSelection } from '~/usecase/hooks/useChatSelection';
import { formatCombo, getBinding } from '~/usecase/util/keybindings';
import { foldChatState } from '~/usecase/converter/chatSession.converter';
import { useChatPromptSource } from '~/usecase/hooks/useChatPromptSource';
import { DEFAULT_PROJECT, projectName } from '~/usecase/util/projectLayout';

export interface HomePrompt {
  text: string;
  images: string[];
  project: string | null;
  selection: ChatAgentSelection;
}

export interface HomeViewActions {
  onAddProject: () => void;
  onSwitchToCanvas: () => void;
  onStartChat: (prompt: HomePrompt) => void;
  onNewTerminal: (project: string | null) => void;
  onPickFolder: (startPath?: string) => Promise<string | null>;
}

interface HomeViewProps {
  actions: HomeViewActions;
  recentProjects: string[];
  activeProject: string | null;
}

const HOME_ID = 'home';
const NO_CHAT_STATE = foldChatState([]);
const noop = () => undefined;
const never = () => false;

const HomeView = ({ actions, activeProject, recentProjects }: HomeViewProps) => {
  const [project, setProject] = React.useState(activeProject === DEFAULT_PROJECT ? null : activeProject);
  const [menu, setMenu] = React.useState<{ x: number; y: number } | null>(null);
  const controllerRef = React.useRef<PromptEditorController | null>(null);
  const { catalog, favorites, selection, prefsReady, refreshModels, toggleFavorite, changeSelection } = useChatSelection({ enabled: true, cwd: project });

  React.useEffect(() => controllerRef.current?.focus(true), []);

  const startChat = (text: string, images: string[]) => {
    if (!prefsReady) return false;
    actions.onStartChat({ text, images, project, selection });
    return true;
  };

  const source = useChatPromptSource({
    tileId: HOME_ID,
    catalog,
    favorites,
    selection,
    changeSelection,
    toggleFavorite,
    refreshModels,
    session: null,
    chatState: NO_CHAT_STATE,
    pendingPermissionId: null,
    lastCost: null,
    compacting: false,
    cwd: project ?? '',
    send: startChat,
    compact: never,
    newChat: noop,
    interrupt: noop,
    viewingSubagent: '',
    viewSubagent: noop
  });

  const openProjectMenu = (e: React.MouseEvent<HTMLButtonElement>) => {
    const rect = e.currentTarget.getBoundingClientRect();
    setMenu({ x: rect.left, y: rect.bottom + 4 });
  };

  const closeProjectMenu = React.useCallback(() => {
    setMenu(null);
    controllerRef.current?.focus(true);
  }, []);

  const pickFolder = async () => {
    const path = await actions.onPickFolder(project ?? undefined);
    if (path) setProject(path);
    controllerRef.current?.focus(true);
  };

  const choices = recentProjects.filter((path) => path !== DEFAULT_PROJECT);
  const choiceLabel = (path: string): string => {
    const name = projectName(path);
    return choices.some((other) => other !== path && projectName(other) === name) ? path : name;
  };

  const menuItems: ContextMenuEntry[] = [
    { label: 'Without a project', checked: project === null, onSelect: () => setProject(null) },
    'separator',
    ...choices.map((path) => ({
      label: choiceLabel(path),
      checked: path.toLowerCase() === project?.toLowerCase(),
      onSelect: () => setProject(path)
    })),
    ...(choices.length > 0 ? (['separator'] as const) : []),
    { label: 'Choose folder...', checked: false, onSelect: () => void pickFolder() }
  ];

  const openTerminal = () => actions.onNewTerminal(project);

  return (
    <ScrollArea className={styles.root}>
      <div className={styles.content}>
        <img src="/logo.svg" alt="" width={56} height={56} className={styles.logo} />
        <h1 className={styles.title}>What do you want to do?</h1>
        <button type="button" className={styles.project} onClick={openProjectMenu} aria-haspopup="menu" aria-expanded={menu !== null}>
          <span>{project ? 'Work in' : 'Work'}</span>
          <strong>{project ? projectName(project) : 'without a project'}</strong>
          <ChevronDown size={12} strokeWidth={2} />
        </button>

        <div className={styles.composer}>
          <PromptBar inline active source={source} controllerRef={controllerRef} />
        </div>

        <div className={styles.shortcuts}>
          <button type="button" className={styles.shortcut} onClick={openTerminal}>
            <SquareTerminal size={14} strokeWidth={1.75} />
            <span>New terminal</span>
            <kbd>{formatCombo(getBinding('tile.new'))}</kbd>
          </button>
          <button type="button" className={styles.shortcut} onClick={actions.onAddProject}>
            <FolderPlus size={14} strokeWidth={1.75} />
            <span>Add project</span>
          </button>
          <button type="button" className={styles.shortcut} onClick={actions.onSwitchToCanvas}>
            <LayoutGrid size={14} strokeWidth={1.75} />
            <span>Switch to Canvas</span>
            <kbd>{formatCombo(getBinding('view.toggleMode'))}</kbd>
          </button>
        </div>
      </div>
      {menu && <ContextMenu x={menu.x} y={menu.y} items={menuItems} onClose={closeProjectMenu} />}
    </ScrollArea>
  );
};

export default HomeView;
