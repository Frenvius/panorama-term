import type { DirEntry } from '~/adapter/fs/fs.client';

import React from 'react';

import { listFolders } from '~/adapter/fs/fs.client';

interface Listing {
  dir: string;
  failed: boolean;
  folders: DirEntry[];
}

export interface FolderListing {
  folders: DirEntry[];
  status: 'loading' | 'ready' | 'failed';
}

const NO_FOLDERS: DirEntry[] = [];

export const useFolderListing = (dir: string): FolderListing => {
  const [listing, setListing] = React.useState<Listing | null>(null);

  React.useEffect(() => {
    let alive = true;
    const settle = (next: Listing) => {
      if (alive) setListing(next);
    };
    listFolders(dir).then(
      (folders) => settle({ dir, folders, failed: false }),
      () => settle({ dir, folders: NO_FOLDERS, failed: true })
    );
    return () => {
      alive = false;
    };
  }, [dir]);

  if (listing?.dir !== dir) return { folders: NO_FOLDERS, status: 'loading' };
  return { folders: listing.folders, status: listing.failed ? 'failed' : 'ready' };
};
