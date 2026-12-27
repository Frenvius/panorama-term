import React from 'react';

import styles from './styles.module.scss';
import ImageViewer from '~/components/commons/ImageViewer';
import { useReservedImageSize } from '~/usecase/hooks/useReservedImageSize';

interface ChatImageProps {
  alt: string;
  path?: string;
  title?: string;
  sizeKey: string;
  className: string;
  src: string | null;
  fallback?: React.ReactNode;
}

const ChatImage = ({ src, alt, path, title, sizeKey, className, fallback = null }: ChatImageProps) => {
  const [open, setOpen] = React.useState(false);
  const { imageRef, markLoaded, reserved } = useReservedImageSize(`${className}:${sizeKey}`, src);

  const openViewer = (e: React.SyntheticEvent) => {
    if (e.currentTarget.closest('a')) return;
    e.preventDefault();
    e.stopPropagation();
    setOpen(true);
  };
  const openOnKey = (e: React.KeyboardEvent) => {
    if (e.key === 'Enter' || e.key === ' ') openViewer(e);
  };
  const closeViewer = React.useCallback(() => setOpen(false), []);

  if (src === null) return reserved ? <span title={title} style={reserved} className={className} /> : fallback;

  return (
    <>
      <img
        src={src}
        alt={alt}
        role="button"
        ref={imageRef}
        title={title}
        tabIndex={0}
        style={reserved}
        data-local-path={path}
        className={`${styles.image} ${className}`}
        aria-label={alt ? `Open image: ${alt}` : 'Open image'}
        onLoad={markLoaded}
        onClick={openViewer}
        onKeyDown={openOnKey}
      />
      {open && <ImageViewer src={src} onClose={closeViewer} />}
    </>
  );
};

export default ChatImage;
