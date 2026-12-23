import type { DockSide } from '~/domain/interfaces/dock.interface';

import { PanelLeftOpen, PanelRightOpen } from 'lucide-react';

import { formatCombo, getBinding } from '~/usecase/util/keybindings';

import styles from './styles.module.scss';

interface SidebarRevealProps {
  side: DockSide;
  floating?: boolean;
  onOpen: () => void;
}

const SidebarReveal = ({ side, onOpen, floating }: SidebarRevealProps) => {
  const label = `Open ${side} sidebar`;
  const OpenIcon = side === 'left' ? PanelLeftOpen : PanelRightOpen;

  return (
    <button
      type="button"
      onClick={onOpen}
      data-side={side}
      aria-label={label}
      data-tooltip={label}
      className={styles.reveal}
      data-tooltip-place="bottom"
      data-floating={floating || undefined}
      data-shortcut={formatCombo(getBinding(side === 'left' ? 'view.navigator' : 'view.inspector'))}
    >
      <OpenIcon size={14} strokeWidth={1.75} />
    </button>
  );
};

export default SidebarReveal;
