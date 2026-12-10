import type { Task, Limits, Dispatch, RunStatus } from '~/domain/interfaces/orch.interface';

import React from 'react';
import { X, File, Play, Check, Clock, Undo2, Square, Pencil, RotateCcw, GitCompare, GitMerge, ExternalLink, FileText, ArrowLeftRight, History } from 'lucide-react';

import MarkdownView from '~/components/MarkdownView';
import EditForm from './EditForm';
import styles from './styles.module.scss';
import ReopenForm from './ReopenForm';
import AcceptForm from './AcceptForm';
import CardButton from './CardButton';
import RoutingInfo from './RoutingInfo';
import { latestDispatch } from '../columns';
import { cancelTask, updateTask, taskAccept, startWorker, workerStop, resolveConflict, OrchError } from '~/adapter/orch/orch.client';
import { totalCost, formatDuration, conflictFiles } from '~/usecase/util/orch';
import { waitLabel, decisionLine } from '~/usecase/util/orchRouting';
import { requestOrchDiff, requestShowWorker } from '~/usecase/util/orchBoardRequest';

export interface TaskCardProps {
  task: Task;
  runId: string;
  runRepo: string;
  runTitle: string;
  limits: Limits;
  runStatus: RunStatus;
  dispatches: Dispatch[];
  runBaseSha?: string;
}

type InlineView = 'reopen' | 'edit' | 'confirm-retry' | 'report' | 'routing' | 'accept' | null;

type Verification = NonNullable<Dispatch['verifications']>[number];

const verifyFailureLine = (v: Verification | undefined): string => {
  if (!v) return 'Worker done, verification failed';
  if (v.timedOut) return `Worker done, verification timed out: ${v.command}`;
  return `Worker done, verification failed: ${v.command} (exit ${v.exitCode ?? 'unknown'})`;
};

const conflictLabel = (count: number) => `Merge conflict: ${count} ${count === 1 ? 'file' : 'files'}`;

const FLAGGED_STATUS: Partial<Record<Task['status'], string>> = {
  failed: 'failed',
  blocked: 'blocked',
  verifying: 'verifying',
  cancelled: 'cancelled'
};

const TaskCard = ({ task, limits, dispatches, runId, runRepo, runTitle, runStatus, runBaseSha }: TaskCardProps) => {
  const dispatch = latestDispatch(task, dispatches);
  const [actionError, setActionError] = React.useState<string | null>(null);
  const [inlineView, setInlineView] = React.useState<InlineView>(null);
  const [acting, setActing] = React.useState(false);

  const profile = dispatch ? [dispatch.profile, dispatch.model].filter(Boolean).join(':') : task.profile;
  const elapsed = dispatch ? formatDuration(dispatch.startedAt, dispatch.endedAt) : undefined;
  const fileCount = dispatch?.filesModified.length ?? 0;
  const taskCost = totalCost(dispatches.filter((d) => d.taskId === task.id));
  const runPaused = runStatus === 'paused';
  const live = dispatch?.live ?? false;
  const starting = dispatch?.starting ?? false;
  const waiting = dispatch?.agentStatus === 'waiting' || (task.status === 'dispatched' && dispatch?.waiting === true);
  const flag = FLAGGED_STATUS[task.status];
  const conflicted = conflictFiles(task);
  const hasConflict = conflicted.length > 0;
  const isVerifyFailed = task.status === 'failed' && dispatch?.status === 'reported';
  const lastVerification = isVerifyFailed ? dispatch?.verifications?.at(-1) : undefined;
  const verifyFlag = isVerifyFailed ? 'verify failed' : flag;
  const flagLabel = hasConflict ? conflictLabel(conflicted.length) : verifyFlag;
  const failureReason = dispatch?.summary ? dispatch.summary.split('\n')[0] : null;
  const decision = dispatch ? decisionLine(dispatch) : null;
  const hasRouting = task.routing === 1 && dispatches.some((d) => d.taskId === task.id);

  const handleShowWorker = () => {
    if (!dispatch?.tileId) return;
    requestShowWorker({
      tileId: dispatch.tileId,
      cwd: dispatch.worktree ?? '',
      group: { id: runId, title: runTitle }
    });
  };

  const handleDiff = () => {
    if (!dispatch) return;
    const file = dispatch.filesModified[0];
    if (!file) return;
    if (dispatch.worktree && !dispatch.headSha) {
      requestOrchDiff({ root: dispatch.worktree, file, base: runBaseSha });
    } else {
      requestOrchDiff({ root: runRepo, file, commit: dispatch.headSha });
    }
  };

  const handleCardClick = () => {
    if (isClickable) handleShowWorker();
  };

  const handleShowBtnClick = (e: React.MouseEvent) => {
    e.stopPropagation();
    handleShowWorker();
  };

  const handleDiffBtnClick = (e: React.MouseEvent) => {
    e.stopPropagation();
    handleDiff();
  };

  const handleCancelBtnClick = (e: React.MouseEvent) => {
    e.stopPropagation();
    setActionError(null);
    cancelTask({ runId, taskId: task.id })
      .catch((err) => setActionError(err instanceof Error ? err.message : String(err)));
  };

  const handlePlayClick = (e: React.MouseEvent) => {
    e.stopPropagation();
    setActionError(null);
    setActing(true);
    startWorker({ runId, taskId: task.id, by: 'user' })
      .catch((err) => setActionError(err instanceof Error ? err.message : String(err)))
      .finally(() => setActing(false));
  };

  const handleResolveClick = (e: React.MouseEvent) => {
    e.stopPropagation();
    setActionError(null);
    setActing(true);
    resolveConflict({ runId, taskId: task.id })
      .catch((err) => setActionError(err instanceof Error ? err.message : String(err)))
      .finally(() => setActing(false));
  };

  const handlePlayAgainClick = (e: React.MouseEvent) => {
    e.stopPropagation();
    setActionError(null);
    setActing(true);
    startWorker({ runId, taskId: task.id, by: 'user', retryOf: dispatch?.id })
      .catch((err) => {
        if (err instanceof OrchError && err.code === 'live_attempt') {
          setInlineView('confirm-retry');
        } else {
          setActionError(err instanceof Error ? err.message : String(err));
        }
      })
      .finally(() => setActing(false));
  };

  const handleStopAndRetry = (e: React.MouseEvent) => {
    e.stopPropagation();
    setActionError(null);
    setActing(true);
    startWorker({ runId, taskId: task.id, by: 'user', retryOf: dispatch?.id, stopLive: true })
      .then(() => setInlineView(null))
      .catch((err) => setActionError(err instanceof Error ? err.message : String(err)))
      .finally(() => setActing(false));
  };

  const handleShowLiveAttempt = (e: React.MouseEvent) => {
    e.stopPropagation();
    const liveAttempt = dispatches.find((d) => d.taskId === task.id && d.live);
    if (!liveAttempt?.tileId) return;
    requestShowWorker({
      tileId: liveAttempt.tileId,
      cwd: liveAttempt.worktree ?? '',
      group: { id: runId, title: runTitle }
    });
    setInlineView(null);
  };

  const handleStopWorker = (e: React.MouseEvent) => {
    e.stopPropagation();
    if (!dispatch?.id) return;
    setActionError(null);
    workerStop({ runId, dispatchId: dispatch.id })
      .catch((err) => setActionError(err instanceof Error ? err.message : String(err)));
  };

  const handleEditClick = (e: React.MouseEvent) => {
    e.stopPropagation();
    setInlineView('edit');
  };

  const handleOwnerClick = (e: React.MouseEvent) => {
    e.stopPropagation();
    setActionError(null);
    setActing(true);
    updateTask({ runId, taskId: task.id, owner: task.owner === 'user' ? 'coordinator' : 'user', by: 'user' })
      .catch((err) => setActionError(err instanceof Error ? err.message : String(err)))
      .finally(() => setActing(false));
  };

  const handleAcceptClick = (e: React.MouseEvent) => {
    e.stopPropagation();
    setActionError(null);
    setActing(true);
    updateTask({ runId, taskId: task.id, status: 'completed', by: 'user' })
      .catch((err) => setActionError(err instanceof Error ? err.message : String(err)))
      .finally(() => setActing(false));
  };

  const handleReopenClick = (e: React.MouseEvent) => {
    e.stopPropagation();
    setInlineView('reopen');
  };

  const handleReopenSubmit = (note: string) => {
    setActionError(null);
    setActing(true);
    const spec = note ? `${task.spec}\n\nReviewer note: ${note}` : task.spec;
    updateTask({ runId, taskId: task.id, status: 'pending', spec, by: 'user' })
      .then(() => setInlineView(null))
      .catch((err) => setActionError(err instanceof Error ? err.message : String(err)))
      .finally(() => setActing(false));
  };

  const handleEditSubmit = (spec: string, prof: string, rev: boolean) => {
    setActionError(null);
    setActing(true);
    updateTask({ runId, taskId: task.id, spec, profile: prof || undefined, review: rev, by: 'user' })
      .then(() => setInlineView(null))
      .catch((err) => setActionError(err instanceof Error ? err.message : String(err)))
      .finally(() => setActing(false));
  };

  const handleReportClick = (e: React.MouseEvent) => {
    e.stopPropagation();
    setInlineView('report');
  };

  const handleRoutingClick = (e: React.MouseEvent) => {
    e.stopPropagation();
    setInlineView('routing');
  };

  const stopPropagation = (e: React.MouseEvent) => e.stopPropagation();

  const handleInlineCancel = () => setInlineView(null);

  const handleVerifyAcceptClick = (e: React.MouseEvent) => {
    e.stopPropagation();
    setInlineView('accept');
  };

  const handleAcceptSubmit = (note: string) => {
    setActionError(null);
    setActing(true);
    taskAccept({ runId, taskId: task.id, note, by: 'user' })
      .then(() => setInlineView(null))
      .catch((err) => setActionError(err instanceof Error ? err.message : String(err)))
      .finally(() => setActing(false));
  };

  const isClickable = live && !!dispatch?.tileId;
  const hasDiff = fileCount > 0;
  const hasChips = !!(flag || task.role || profile || task.attempts > 1);
  const hasStats = !!(starting || live || elapsed || hasDiff || taskCost != null);

  const showBtn = isClickable && <CardButton label="Show worker" icon={ExternalLink} onClick={handleShowBtnClick} />;
  const diffBtn = hasDiff && <CardButton label="Diff" icon={GitCompare} onClick={handleDiffBtnClick} />;
  const cancelBtn = <CardButton label="Cancel task" icon={X} tone="cancel" onClick={handleCancelBtnClick} />;

  const actions = (
    <>
      <CardButton label={task.owner === 'user' ? 'Hand to coordinator' : 'Take over'} icon={ArrowLeftRight} disabled={acting} onClick={handleOwnerClick} />
      {dispatch?.report && <CardButton label="Report" icon={FileText} onClick={handleReportClick} />}
      {hasRouting && <CardButton label="Routing history" icon={History} onClick={handleRoutingClick} />}
      {task.status === 'pending' && (
        <>
          <CardButton
            tone="play"
            label="Start"
            icon={Play}
            disabled={acting || runPaused || !task.ready}
            hint={runPaused ? 'Run is paused' : !task.ready ? 'Dependencies not done' : 'Start this task'}
            onClick={handlePlayClick}
          />
          {showBtn}
          <CardButton label="Edit" icon={Pencil} onClick={handleEditClick} />
          {cancelBtn}
        </>
      )}

      {task.status === 'dispatched' && (
        <>
          {showBtn}
          <CardButton label="Stop" icon={Square} tone="stop" onClick={handleCancelBtnClick} />
        </>
      )}

      {task.status === 'waiting' && (
        <>
          {showBtn}
          {cancelBtn}
        </>
      )}

      {task.status === 'verifying' && (
        <>
          {showBtn}
          {diffBtn}
        </>
      )}

      {task.status === 'review' && (
        <>
          <CardButton label="Accept" icon={Check} tone="accept" disabled={acting} onClick={handleAcceptClick} />
          <CardButton label="Reopen with a note" icon={Undo2} onClick={handleReopenClick} />
          {showBtn}
          {diffBtn}
        </>
      )}

      {task.status === 'failed' && isClickable && (
        <>
          {showBtn}
          <CardButton label="Stop worker" icon={Square} tone="stop" onClick={handleStopWorker} />
          {isVerifyFailed && <CardButton label="Accept" icon={Check} tone="accept" disabled={acting} onClick={handleVerifyAcceptClick} />}
        </>
      )}

      {task.status === 'failed' && !isClickable && (
        <>
          {isVerifyFailed && <CardButton label="Accept" icon={Check} tone="accept" disabled={acting} onClick={handleVerifyAcceptClick} />}
          <CardButton
            tone="play"
            label="Retry"
            icon={RotateCcw}
            disabled={acting || runPaused}
            hint={runPaused ? 'Run is paused' : 'Retry this task'}
            onClick={handlePlayAgainClick}
          />
          {cancelBtn}
        </>
      )}

      {task.status === 'blocked' && (
        <>
          {hasConflict && (
            <CardButton
              tone="play"
              label="Resolve"
              icon={GitMerge}
              disabled={acting || runPaused}
              hint={runPaused ? 'Run is paused' : 'Resolve: a worker merges this task into the integration branch and fixes the conflict'}
              onClick={handleResolveClick}
            />
          )}
          {showBtn}
          {cancelBtn}
        </>
      )}

      {task.status === 'completed' && diffBtn}
    </>
  );

  return (
    <div className={styles.card} title={task.ownerReason} data-clickable={isClickable ? '' : undefined} onClick={handleCardClick}>
      <div className={styles.cardHead}>
        <span className={styles.cardId} onClick={stopPropagation}>{task.id}</span>
        <span className={styles.cardTitle}>{task.title}</span>
        {waiting && <span className={styles.waitBadge}>needs approval</span>}
        {task.owner === 'user' && <span className={styles.ownerBadge}>you</span>}
      </div>

      {(task.status === 'failed' || task.status === 'blocked') && failureReason && (
        <div className={styles.failureReason} title={dispatch?.summary}>{failureReason}</div>
      )}

      {task.status === 'waiting' && task.wait && (
        <span className={styles.waitChip} data-kind={task.wait.kind} title={task.wait.reason}>
          {waitLabel(task.wait, Date.now())}
        </span>
      )}

      {inlineView === 'routing' && (
        <div className={styles.inlinePanel} onClick={stopPropagation}>
          <RoutingInfo task={task} limits={limits} dispatches={dispatches} latest={dispatch} />
          <button type="button" className={styles.cardBtn} onClick={handleInlineCancel}>Close</button>
        </div>
      )}

      {isVerifyFailed && inlineView === null && (
        <div className={styles.infoMsg}>
          {verifyFailureLine(lastVerification)}
        </div>
      )}

      {task.status === 'failed' && !isVerifyFailed && live && inlineView === null && (
        <div className={styles.infoMsg}>failed, but the agent is still running</div>
      )}

      {inlineView === 'report' && dispatch?.report && (
        <div className={styles.inlinePanel} onClick={stopPropagation}>
          <button type="button" className={styles.cardBtn} onClick={handleInlineCancel}>Close report</button>
          <MarkdownView path={runRepo} source={dispatch.report} />
        </div>
      )}

      {inlineView === 'reopen' && (
        <ReopenForm onSubmit={handleReopenSubmit} onCancel={handleInlineCancel} submitting={acting} />
      )}

      {inlineView === 'accept' && (
        <AcceptForm onSubmit={handleAcceptSubmit} onCancel={handleInlineCancel} submitting={acting} />
      )}

      {inlineView === 'edit' && (
        <EditForm task={task} onSubmit={handleEditSubmit} onCancel={handleInlineCancel} submitting={acting} />
      )}

      {inlineView === 'confirm-retry' && (
        <div className={styles.retryConfirm}>
          <span className={styles.retryMsg}>An attempt is still running.</span>
          <div className={styles.retryActions}>
            <button type="button" className={`${styles.cardBtn} ${styles.stopBtn}`} disabled={acting} onClick={handleStopAndRetry}>
              Stop it and start new
            </button>
            <button type="button" className={styles.cardBtn} onClick={handleShowLiveAttempt}>
              Show it
            </button>
            <button type="button" className={styles.cardBtn} onClick={handleInlineCancel}>
              Cancel
            </button>
          </div>
        </div>
      )}

      {hasChips && (
        <div className={styles.cardChips}>
          {flag && (
            <span className={styles.flagChip} data-status={task.status} title={hasConflict ? conflicted.join('\n') : undefined}>
              {flagLabel}
            </span>
          )}
          {task.role && <span className={styles.roleChip}>{task.role}</span>}
          {profile && <span className={styles.modelChip} title={decision ?? profile}>{profile}</span>}
          {task.attempts > 1 && <span className={styles.metaChip}>#{task.attempts}</span>}
        </div>
      )}

      {(hasStats || inlineView === null) && (
        <div className={styles.cardFoot}>
          <div className={styles.cardMeta}>
            {starting ? (
              <span className={styles.startingChip}>starting</span>
            ) : (
              live && <span className={styles.liveDot} />
            )}
            {elapsed && (
              <span className={styles.metaDim}>
                <Clock size={11} strokeWidth={2} />
                {elapsed}
              </span>
            )}
            {hasDiff && (
              <span className={styles.metaDim}>
                <File size={11} strokeWidth={2} />
                {fileCount} {fileCount === 1 ? 'file' : 'files'}
              </span>
            )}
            {taskCost != null && <span className={styles.metaDim}>${taskCost.toFixed(4)}</span>}
          </div>
          {inlineView === null && <div className={styles.cardActions}>{actions}</div>}
        </div>
      )}

      {actionError && <div className={styles.stopError}>{actionError}</div>}
    </div>
  );
};

export default TaskCard;
