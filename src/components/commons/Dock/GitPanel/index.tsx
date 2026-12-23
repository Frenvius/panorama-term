import GitTab from '~/components/Canvas/Navigator/GitTab';
import CrashNotice from '~/components/commons/CrashNotice';
import ErrorBoundary from '~/components/commons/ErrorBoundary';
import RecentLayers from '~/components/commons/RecentLayers';
import styles from '~/components/commons/Dock/panels.module.scss';

export interface GitPanelProps {
  activeDiff: string | null;
  root: string | null;
  onDiffFiles: (files: string[]) => void;
  onOpenFile: (root: string, filePath: string) => void;
  onOpenDiff: (root: string, filePath: string, commit?: string) => void;
}

const KEPT_REPOS = 3;

const crashFallback = (retry: () => void) => (
  <CrashNotice title="Source control panel hit an error" action="Reload panel" onAction={retry} />
);

const GitPanel = ({ activeDiff, root, onDiffFiles, onOpenDiff, onOpenFile }: GitPanelProps) => {
  const handleOpenFile = (file: string) => {
    if (root) onOpenFile(root, file);
  };

  const renderRepo = (repoRoot: string, shown: boolean) => (
    <ErrorBoundary fallback={crashFallback}>
      <GitTab
        query=""
        shown={shown}
        root={repoRoot}
        onFiles={onDiffFiles}
        onOpenDiff={onOpenDiff}
        onOpenFile={handleOpenFile}
        active={shown ? activeDiff : null}
      />
    </ErrorBoundary>
  );

  return (
    <div className={styles.layers}>
      {!root && <div className={styles.empty}>Open a project or terminal to see source control</div>}
      <RecentLayers limit={KEPT_REPOS} activeId={root} className={styles.layer}>
        {renderRepo}
      </RecentLayers>
    </div>
  );
};

export default GitPanel;
