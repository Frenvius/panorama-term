import React from 'react';
import { PanelLeft, PanelRight } from 'lucide-react';

import { formatCombo, getBinding } from '~/usecase/util/keybindings';
import { getFocusSidebars, subscribeFocusSidebars } from '~/usecase/util/focusSidebars';

import styles from './styles.module.scss';

const SidebarToggles = () => {
  const sidebars = React.useSyncExternalStore(subscribeFocusSidebars, getFocusSidebars);

  if (sidebars.length === 0) return null;

  return (
    <div className={styles.toggles}>
      {sidebars.map(({ side, open, toggle }) => {
        const Icon = side === 'left' ? PanelLeft : PanelRight;
        return (
          <button
            key={side}
            type="button"
            onClick={toggle}
            className={styles.toggle}
            aria-pressed={open}
            aria-label={`Toggle ${side} sidebar`}
            data-tooltip={`${open ? 'Close' : 'Open'} ${side} sidebar`}
            data-tooltip-place="bottom"
            data-shortcut={formatCombo(getBinding(side === 'left' ? 'view.navigator' : 'view.inspector'))}
          >
            <Icon size={15} strokeWidth={1.75} />
          </button>
        );
      })}
    </div>
  );
};

export default SidebarToggles;
