import React from 'react';

import { isRemote } from '~/adapter/transport';
import { revealPath } from '~/adapter/shell/shell.client';

interface LocalLinkProps {
  path: string;
  children: React.ReactNode;
}

const LocalLink = ({ path, children }: LocalLinkProps) => {
  const remote = isRemote();

  const reveal = (e: React.MouseEvent<HTMLAnchorElement>) => {
    e.preventDefault();
    if (!remote) revealPath(path);
  };

  return (
    <a href="#" title={path} data-local-path={path} aria-disabled={remote} onClick={reveal}>
      {children}
    </a>
  );
};

export default LocalLink;
