import styles from './styles.module.scss';
import { isRemote } from '~/adapter/transport';
import { revealPath } from '~/adapter/shell/shell.client';
import { useFileObjectUrl } from '~/usecase/hooks/useFileObjectUrl';

interface LocalImageProps {
  path: string;
  alt: string;
}

const LocalImage = ({ path, alt }: LocalImageProps) => {
  const remote = isRemote();
  const src = useFileObjectUrl(path, !remote);

  const reveal = () => revealPath(path);

  if (!src) return <span className={styles.missing}>{alt}</span>;

  return (
    <button type="button" className={styles.button} title={path} disabled={remote} onClick={reveal}>
      <img src={src} alt={alt} className={styles.image} />
    </button>
  );
};

export default LocalImage;
