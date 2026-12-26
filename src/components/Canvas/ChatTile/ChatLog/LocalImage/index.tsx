import ChatImage from '../ChatImage';
import styles from './styles.module.scss';
import { isRemote } from '~/adapter/transport';
import { useFileObjectUrl } from '~/usecase/hooks/useFileObjectUrl';

interface LocalImageProps {
  path: string;
  alt: string;
}

const LocalImage = ({ path, alt }: LocalImageProps) => {
  const src = useFileObjectUrl(path, !isRemote());

  return (
    <ChatImage
      src={src}
      alt={alt}
      title={path}
      sizeKey={path}
      className={styles.image}
      fallback={<span className={styles.missing}>{alt}</span>}
    />
  );
};

export default LocalImage;
