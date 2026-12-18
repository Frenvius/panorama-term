import type { SentFile } from '~/usecase/util/sentFiles';

import { ChevronRight, FileText } from 'lucide-react';

import styles from './styles.module.scss';
import { isRemote } from '~/adapter/transport';
import { revealPath } from '~/adapter/shell/shell.client';
import { parseSentFiles } from '~/usecase/util/sentFiles';
import { useFileObjectUrl } from '~/usecase/hooks/useFileObjectUrl';

interface SentFilesProps {
  input: unknown;
  cwd: string;
}

interface SentFileItemProps {
  file: SentFile;
}

const SentFileItem = ({ file }: SentFileItemProps) => {
  const src = useFileObjectUrl(file.path, file.image);
  const remote = isRemote();

  const reveal = () => revealPath(file.path);

  return (
    <div className={styles.file}>
      <button type="button" className={styles.chip} title={file.path} disabled={remote} onClick={reveal}>
        <FileText size={12} />
        <span className={styles.name}>{file.name}</span>
        <ChevronRight size={12} />
      </button>
      {src && (
        <button type="button" className={styles.thumbnailButton} disabled={remote} onClick={reveal}>
          <img src={src} alt={file.name} className={styles.thumbnail} />
        </button>
      )}
    </div>
  );
};

const SentFiles = ({ input, cwd }: SentFilesProps) => {
  const { caption, files } = parseSentFiles(input, cwd);

  return (
    <div className={styles.root}>
      {caption && <div className={styles.caption}>{caption}</div>}
      {files.map((file) => (
        <SentFileItem key={file.path} file={file} />
      ))}
    </div>
  );
};

export default SentFiles;
