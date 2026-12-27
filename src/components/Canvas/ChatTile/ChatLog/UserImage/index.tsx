import ChatImage from '../ChatImage';
import styles from './styles.module.scss';
import { useTempImageUrl } from '~/usecase/hooks/useTempImageUrl';

interface UserImageProps {
  path: string;
}

const UserImage = ({ path }: UserImageProps) => {
  const src = useTempImageUrl(path);

  return <ChatImage src={src} alt="" path={path} sizeKey={path} className={styles.thumbnail} />;
};

export default UserImage;
