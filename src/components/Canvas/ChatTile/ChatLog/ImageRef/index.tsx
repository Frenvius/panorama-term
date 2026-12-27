import React from 'react';
import { Image } from 'lucide-react';

import styles from './styles.module.scss';
import ImageViewer from '~/components/commons/ImageViewer';
import { useTempImageUrl } from '~/usecase/hooks/useTempImageUrl';

interface ImageRefProps {
  path: string;
  label: string;
}

const ImageRef = ({ path, label }: ImageRefProps) => {
  const [open, setOpen] = React.useState(false);
  const src = useTempImageUrl(open ? path : null);

  const openViewer = (e: React.MouseEvent) => {
    e.stopPropagation();
    setOpen(true);
  };
  const closeViewer = React.useCallback(() => setOpen(false), []);

  return (
    <>
      <button type="button" title={path} data-local-path={path} className={styles.imageRef} aria-label={`Open ${label}`} onClick={openViewer}>
        <Image size={11} strokeWidth={2} />
        {label}
      </button>
      {src && <ImageViewer src={src} onClose={closeViewer} />}
    </>
  );
};

export default ImageRef;
