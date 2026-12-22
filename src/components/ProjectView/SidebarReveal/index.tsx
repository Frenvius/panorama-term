import type { DockSide } from '~/domain/interfaces/dock.interface';

import { formatCombo, getBinding } from '~/usecase/util/keybindings';

import styles from './styles.module.scss';

interface SidebarRevealProps {
  side: DockSide;
  onOpen: () => void;
}

const SidebarReveal = ({ side, onOpen }: SidebarRevealProps) => (
  <div className={styles.zone} data-side={side}>
    <button
      type="button"
      onClick={onOpen}
      className={styles.reveal}
      aria-label={`Open ${side} sidebar`}
      data-tooltip={`Open ${side} sidebar`}
      data-tooltip-place={side === 'left' ? 'right' : 'left'}
      data-shortcut={formatCombo(getBinding(side === 'left' ? 'view.navigator' : 'view.inspector'))}
    />
  </div>
);

export default SidebarReveal;
