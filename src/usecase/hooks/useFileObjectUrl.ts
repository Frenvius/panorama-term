import React from 'react';

import { readFileBytes } from '~/adapter/fs/fs.client';

export const useFileObjectUrl = (path: string, enabled: boolean): string | null => {
  const [url, setUrl] = React.useState<string | null>(null);

  React.useEffect(() => {
    if (!enabled) return;
    let cancelled = false;
    let objectUrl: string | null = null;
    readFileBytes(path)
      .then((buf) => {
        if (cancelled) return;
        objectUrl = URL.createObjectURL(new Blob([buf]));
        setUrl(objectUrl);
      })
      .catch(() => setUrl(null));
    return () => {
      cancelled = true;
      if (objectUrl) URL.revokeObjectURL(objectUrl);
    };
  }, [path, enabled]);

  return url;
};
