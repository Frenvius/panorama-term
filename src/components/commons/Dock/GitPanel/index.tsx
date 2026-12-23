import GitTab from '~/components/Canvas/Navigator/GitTab';
import CrashNotice from '~/components/commons/CrashNotice';
import ErrorBoundary from '~/components/commons/ErrorBoundary';
import styles from '~/components/commons/Dock/panels.module.scss';

export interface GitPanelProps {
  activeDiff: string | null;
  root: string | null;
  onDiffFiles: (files: string[]) => void;
  onOpenFile: (root: string, filePath: string) => void;
  onOpenDiff: (root: string, filePath: string, commit?: string) => void;
}

const crashFallback = (retry: () => void) => (
  <CrashNotice title="Source control panel hit an error" action="Reload panel" onAction={retry} />
);

const GitPanel = ({ activeDiff, root, onDiffFiles, onOpenDiff, onOpenFile }: GitPanelProps) => {
  const handleOpenFile = (file: string) => {
    if (root) onOpenFile(root, file);
  };

  return root ? (
    <ErrorBoundary fallback={crashFallback}>
      <GitTab
        query=""
        active={activeDiff}
        key={root}
        root={root}
        onFiles={onDiffFiles}
        onOpenDiff={onOpenDiff}
        onOpenFile={handleOpenFile}
      />
    </ErrorBoundary>
  ) : (
    <div className={styles.empty}>Open a project or terminal to see source control</div>
  );
};

export default GitPanel;
