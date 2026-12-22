import React from 'react';
import { ChevronRight } from 'lucide-react';

import { folderCrumbs } from '~/usecase/util/folderPath';

import styles from './styles.module.scss';

interface BreadcrumbsProps {
  dir: string;
  onOpen: (dir: string) => void;
}

const Breadcrumbs = ({ dir, onOpen }: BreadcrumbsProps) => {
  const navRef = React.useRef<HTMLElement | null>(null);
  const crumbs = folderCrumbs(dir);

  React.useLayoutEffect(() => {
    if (navRef.current) navRef.current.scrollLeft = navRef.current.scrollWidth;
  }, [dir]);

  return (
    <nav ref={navRef} className={styles.crumbs} aria-label="Folder location">
      {crumbs.map((crumb, index) => (
        <React.Fragment key={crumb.dir}>
          {index > 0 && <ChevronRight size={12} strokeWidth={2} className={styles.separator} />}
          <button
            type="button"
            className={styles.crumb}
            onClick={() => onOpen(crumb.dir)}
            aria-current={index === crumbs.length - 1 ? 'location' : undefined}
          >
            {crumb.label}
          </button>
        </React.Fragment>
      ))}
    </nav>
  );
};

export default Breadcrumbs;
