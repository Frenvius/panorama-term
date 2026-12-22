import React from 'react';

import styles from './styles.module.scss';
import ImageViewer from '~/components/commons/ImageViewer';

interface ChatImageProps {
  src: string;
  alt: string;
  title?: string;
  className: string;
}

const ChatImage = ({ src, alt, title, className }: ChatImageProps) => {
  const [open, setOpen] = React.useState(false);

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

  return (
    <>
      <img
        src={src}
        alt={alt}
        role="button"
        title={title}
        tabIndex={0}
        className={`${styles.image} ${className}`}
        aria-label={alt ? `Open image: ${alt}` : 'Open image'}
        onClick={openViewer}
        onKeyDown={openOnKey}
      />
      {open && <ImageViewer src={src} onClose={closeViewer} />}
    </>
  );
};

export default ChatImage;
