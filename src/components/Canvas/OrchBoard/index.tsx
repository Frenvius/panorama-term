import type { Task, RunDetail } from '~/domain/interfaces/orch.interface';

import React from 'react';
import { Plus, RotateCcw, SquareKanban } from 'lucide-react';

import TaskCard from './TaskCard';
import TaskForm from './TaskForm';
import GateBlock from './GateBlock';
import BoardHeader from './BoardHeader';
import ArchivedBoards from './ArchivedBoards';
import styles from './styles.module.scss';
import ScrollArea from '~/components/commons/ScrollArea';
import { createResponseOrder } from '~/usecase/util/responseOrder';
import { holdWheelOverScroller } from '~/usecase/util/wheelScroll';
import { archivedProjectBoards, projectBoards } from '~/usecase/util/boardProject';
import { projectRootPath } from '~/usecase/util/projectLayout';
import { watchOrchEvents } from '~/adapter/ui/ui.client';
import { OrchError, resolveGate, showRun, unarchiveRun } from '~/adapter/orch/orch.client';
import { useOrchCoordinator } from '~/usecase/hooks/useOrchCoordinator';
import { forgetProjectBoard, getProjectLastBoard, requestNewBoard, setProjectLastBoard } from '~/usecase/util/orchBoardRequest';
import { type ColumnId, COLUMN_LABEL, COLUMNS, taskColumn } from './columns';

const RUN_NOT_FOUND = /run not found/i;

const isRunNotFound = (err: unknown): boolean =>
  (err instanceof OrchError && err.code === 'not_found') || (err instanceof Error && RUN_NOT_FOUND.test(err.message));

interface OrchBoardProps {
  runId: string;
  tileId: string;
  cwd: string;
  onPatchOrchTile: (patch: { runId?: string; boardTitle?: string }) => void;
}

const OrchBoard = ({ runId, tileId, cwd, onPatchOrchTile }: OrchBoardProps) => {
  const [detail, setDetail] = React.useState<RunDetail | null>(null);
  const [error, setError] = React.useState<string | null>(null);
  const [resolvingGate, setResolvingGate] = React.useState<string | null>(null);
  const [gateError, setGateError] = React.useState<string | null>(null);
  const [addingTask, setAddingTask] = React.useState(false);
  const [restoreError, setRestoreError] = React.useState<string | null>(null);

  const { allRuns } = useOrchCoordinator(tileId);
  const repo = cwd ? projectRootPath(cwd) : '';
  const projectRuns = repo ? projectBoards(allRuns, repo) : [];
  const archivedRuns = repo ? archivedProjectBoards(allRuns, repo) : [];
  const adoptId = runId
    ? ''
    : (projectRuns.find((s) => s.run.id === getProjectLastBoard(repo)) ??
        [...projectRuns].sort((a, b) => b.run.updatedAt - a.run.updatedAt)[0])?.run.id ?? '';

  const runIdRef = React.useRef(runId);
  runIdRef.current = runId;
  const [issueRequest] = React.useState(createResponseOrder);

  const patchTileRef = React.useRef(onPatchOrchTile);
  patchTileRef.current = onPatchOrchTile;

  const clearMissingBoard = React.useCallback(() => {
    if (getProjectLastBoard(repo) === runId) forgetProjectBoard(runId);
    setError(null);
    patchTileRef.current({ runId: '' });
  }, [repo, runId]);

  const fetchDetail = React.useCallback(() => {
    if (!runId) return;
    const accept = issueRequest();
    const isCurrent = () => runIdRef.current === runId && accept();
    showRun(runId)
      .then(({ ok: _ok, ...d }) => {
        if (!isCurrent()) return;
        setDetail(d as RunDetail);
        setError(null);
      })
      .catch((err) => {
        if (!isCurrent()) return;
        if (isRunNotFound(err)) {
          clearMissingBoard();
          return;
        }
        setError(err instanceof Error ? err.message : String(err));
      });
  }, [runId, issueRequest, clearMissingBoard]);

  React.useEffect(() => {
    if (!runId) {
      setDetail(null);
      return;
    }
    setProjectLastBoard(repo, runId);
    fetchDetail();
    return watchOrchEvents(
      (changedId) => {
        if (!changedId || changedId === runId) fetchDetail();
      },
      fetchDetail
    );
  }, [runId, repo, fetchDetail]);

  React.useEffect(() => {
    if (adoptId) onPatchOrchTile({ runId: adoptId });
  }, [adoptId]);

  React.useEffect(() => {
    if (detail?.run.title) onPatchOrchTile({ boardTitle: detail.run.title });
  }, [detail?.run.title]);

  const handleNewBoard = React.useCallback(() => {
    if (!repo) return;
    requestNewBoard({ repo, tileId });
  }, [repo, tileId]);

  const handleResolve = (gateId: string, resolution: string) => {
    if (!detail) return;
    setResolvingGate(gateId);
    setGateError(null);
    resolveGate({ runId, gateId, resolution })
      .then(fetchDetail)
      .catch((err) => setGateError(err instanceof Error ? err.message : String(err)))
      .finally(() => setResolvingGate(null));
  };

  const openArchived = (id: string) => onPatchOrchTile({ runId: id });

  const restoreArchived = (id: string) => {
    setRestoreError(null);
    unarchiveRun(id)
      .then(() => onPatchOrchTile({ runId: id }))
      .catch((err) => setRestoreError(err instanceof Error ? err.message : String(err)));
  };

  const handleAddTaskOpen = () => setAddingTask(true);
  const handleAddTaskClose = () => setAddingTask(false);

  if (!runId) {
    return (
      <div className={styles.root} onWheel={holdWheelOverScroller}>
        <div className={styles.empty}>
          <SquareKanban size={32} strokeWidth={1.5} className={styles.emptyIcon} />
          <button type="button" className={styles.newBoardBtn} onClick={handleNewBoard}>
            New board...
          </button>
          {archivedRuns.length > 0 && (
            <div className={styles.emptyArchived}>
              <ArchivedBoards runs={archivedRuns} onOpen={openArchived} onRestore={restoreArchived} />
            </div>
          )}
          {restoreError && <div className={styles.gateError}>{restoreError}</div>}
        </div>
      </div>
    );
  }

  if (error) {
    return (
      <div className={styles.root}>
        <div className={styles.errorMsg}>{error}</div>
        <button type="button" className={styles.retryBtn} onClick={fetchDetail}>
          <RotateCcw size={12} strokeWidth={2} />
          Retry
        </button>
      </div>
    );
  }

  if (!detail) {
    return <div className={styles.root}><div className={styles.loading}>Loading...</div></div>;
  }

  const { run, tasks, dispatches, gates } = detail;
  const openGates = gates.filter((g) => g.resolution == null);

  const byColumn: Record<ColumnId, Task[]> = {
    todo: [],
    running: [],
    review: [],
    done: []
  };
  for (const task of tasks) {
    if (task.status !== 'cancelled') byColumn[taskColumn(task)].push(task);
  }
  const cancelled = tasks.filter((t) => t.status === 'cancelled');

  return (
    <div className={styles.root} onWheel={holdWheelOverScroller}>
      <BoardHeader
        run={run}
        cwd={repo}
        dispatches={dispatches}
        projectRuns={projectRuns}
        archivedRuns={archivedRuns}
        onPatchOrchTile={onPatchOrchTile}
        onNewBoard={handleNewBoard}
        onChanged={fetchDetail}
        coordinatorCostUsd={detail.coordinatorCostUsd}
        costByRole={detail.costByRole}
        costByModel={detail.costByModel}
      />
      <ScrollArea className={styles.board}>
        {COLUMNS.map((col) => {
          const colTasks = byColumn[col];
          const count = colTasks.length + (col === 'review' ? openGates.length : 0) +
            (col === 'done' ? cancelled.length : 0);
          return (
            <div key={col} className={styles.column} data-col={col}>
              <div className={styles.colHeader}>
                <span className={styles.colDot} />
                <span className={styles.colLabel}>{COLUMN_LABEL[col]}</span>
                {count > 0 && <span className={styles.colCount}>{count}</span>}
                {col === 'todo' && !addingTask && (
                  <button type="button" className={styles.colAddBtn} onClick={handleAddTaskOpen}>
                    <Plus size={12} strokeWidth={2} />
                    New
                  </button>
                )}
              </div>
              <ScrollArea className={styles.colBody}>
                {col === 'todo' && addingTask && <TaskForm runId={runId} onClose={handleAddTaskClose} />}
                {col === 'review' && openGates.length > 0 && (
                  <>
                    {gateError && <div className={styles.gateError}>{gateError}</div>}
                    {openGates.map((gate) => (
                      <GateBlock
                        key={gate.id}
                        gate={gate}
                        resolving={resolvingGate}
                        onResolve={handleResolve}
                      />
                    ))}
                  </>
                )}
                {colTasks.map((task) => (
                  <TaskCard
                    key={task.id}
                    task={task}
                    runId={runId}
                    runRepo={run.repo}
                    runTitle={run.title}
                    limits={run.limits}
                    runStatus={run.status}
                    dispatches={dispatches}
                    runBaseSha={run.baseSha}
                  />
                ))}
                {col === 'done' && cancelled.map((task) => (
                  <div key={task.id} className={styles.cancelled}>
                    <TaskCard
                      task={task}
                      runId={runId}
                      runRepo={run.repo}
                      runTitle={run.title}
                      limits={run.limits}
                      runStatus={run.status}
                      dispatches={dispatches}
                      runBaseSha={run.baseSha}
                    />
                  </div>
                ))}
                {col === 'todo' && !addingTask && colTasks.length === 0 && (
                  <button type="button" className={styles.emptyAdd} onClick={handleAddTaskOpen}>
                    <Plus size={12} strokeWidth={2} />
                    Add a task
                  </button>
                )}
              </ScrollArea>
            </div>
          );
        })}
      </ScrollArea>
    </div>
  );
};

export default OrchBoard;
