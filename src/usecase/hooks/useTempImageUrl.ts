import React from 'react';

import { readTempImage } from '~/adapter/clipboard/clipboard.client';

export const useTempImageUrl = (path: string | null): string | null => {
  const [url, setUrl] = React.useState<string | null>(null);

  React.useEffect(() => {
    if (!path) return;
    let cancelled = false;
    let objectUrl: string | null = null;
    readTempImage(path)
      .then((loaded) => {
        if (cancelled) {
          URL.revokeObjectURL(loaded);
          return;
        }
        objectUrl = loaded;
        setUrl(loaded);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
      setUrl(null);
      if (objectUrl) URL.revokeObjectURL(objectUrl);
    };
  }, [path]);

  return url;
};
