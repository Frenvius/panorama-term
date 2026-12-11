import type { SpaceMode } from '~/domain/interfaces/space.interface';

import { Columns3, LayoutGrid } from 'lucide-react';

import styles from './styles.module.scss';
import { formatCombo, getBinding } from '~/usecase/util/keybindings';
import { useSpacesContext } from '~/usecase/context/SpacesContext';

const ModeSwitch = () => {
  const { activeSpaceId, activeSpaceMode, setSpaceMode } = useSpacesContext();

  if (!activeSpaceId) return null;

  const selectMode = (mode: SpaceMode) => {
    if (mode !== activeSpaceMode) void setSpaceMode(activeSpaceId, mode);
  };
  const selectCanvas = () => selectMode('canvas');
  const selectProject = () => selectMode('project');
  const shortcut = formatCombo(getBinding('view.toggleMode'));

  return (
    <div className={styles.switch} role="radiogroup" aria-label="Space mode" data-no-drag>
      <button
        type="button"
        role="radio"
        className={styles.option}
        onClick={selectCanvas}
        data-shortcut={shortcut}
        data-tooltip-place="bottom"
        data-tooltip="Canvas mode"
        aria-checked={activeSpaceMode === 'canvas'}
      >
        <LayoutGrid size={13} strokeWidth={1.75} />
        <span>Canvas</span>
      </button>
      <button
        type="button"
        role="radio"
        className={styles.option}
        onClick={selectProject}
        data-shortcut={shortcut}
        data-tooltip-place="bottom"
        data-tooltip="Project mode"
        aria-checked={activeSpaceMode === 'project'}
      >
        <Columns3 size={13} strokeWidth={1.75} />
        <span>Project</span>
      </button>
    </div>
  );
};

export default ModeSwitch;
