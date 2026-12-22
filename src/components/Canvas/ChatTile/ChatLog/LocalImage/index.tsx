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

  if (!src) return <span className={styles.missing}>{alt}</span>;
  return <ChatImage src={src} alt={alt} title={path} className={styles.image} />;
};

export default LocalImage;
