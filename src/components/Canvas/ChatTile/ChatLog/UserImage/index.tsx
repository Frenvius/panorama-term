import React from 'react';

import { readTempImage } from '~/adapter/clipboard/clipboard.client';
import styles from './styles.module.scss';

interface UserImageProps {
  path: string;
}

const UserImage = ({ path }: UserImageProps) => {
  const [src, setSrc] = React.useState<string | null>(null);

  React.useEffect(() => {
    let cancelled = false;
    let url: string | null = null;
    readTempImage(path)
      .then((objectUrl) => {
        if (cancelled) {
          URL.revokeObjectURL(objectUrl);
          return;
        }
        url = objectUrl;
        setSrc(objectUrl);
      })
      .catch(() => setSrc(null));
    return () => {
      cancelled = true;
      if (url) URL.revokeObjectURL(url);
    };
  }, [path]);

  if (!src) return null;
  return <img src={src} alt="" className={styles.thumbnail} />;
};

export default UserImage;
