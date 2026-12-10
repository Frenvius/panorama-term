import type { Run, Dispatch, Autonomy, RunSummary, CostEntry } from '~/domain/interfaces/orch.interface';

import React from 'react';
import { X, Play, Plus, Pause, Trash2, GitBranch, ChevronDown } from 'lucide-react';

import styles from './styles.module.scss';
import AutonomyToggles from './AutonomyToggles';
import { useAgents } from '~/usecase/hooks/useAgents';
import { statusToDotKind } from '~/usecase/util/agents';
import { formatClock } from '~/usecase/util/orchRouting';
import { coordinateRun } from '~/adapter/agents/agents.client';
import { agentForTile, coordinatorCandidates } from '~/usecase/util/agentWaits';
import { formatDuration, totalCost, integrationBranchName } from '~/usecase/util/orch';
import { forgetProjectBoard, getProjectLastBoard, setProjectLastBoard } from '~/usecase/util/orchBoardRequest';
import { archiveRun, deleteRun, setRunCoordinator, setRunStatus, setRunAutonomy, unarchiveRun, updateRun } from '~/adapter/orch/orch.client';
import { BOARD_STATE_LABELS, boardStateFromStatus, boardStateOf, formatRecentActivity, sortBoardsByState, taskProgress } from '~/usecase/util/boardState';

interface BoardHeaderProps {
  run: Run;
  cwd: string;
  dispatches: Dispatch[];
  projectRuns: RunSummary[];
  archivedRuns: RunSummary[];
  onPatchOrchTile: (patch: { runId?: string; boardTitle?: string }) => void;
  onNewBoard: () => void;
  onChanged: () => void;
  coordinatorCostUsd?: number;
  costByRole?: Record<string, CostEntry>;
  costByModel?: Record<string, CostEntry>;
}

const INTEGRATION_HINT = 'Finished tasks are merged here. Your main branch is never touched until you merge this branch yourself.';

const boardRowMeta = (s: RunSummary): string => {
  const { done, total } = taskProgress(s);
  const activity = formatRecentActivity(s.latestActivity ?? s.run.updatedAt);
  return `${BOARD_STATE_LABELS[boardStateOf(s)]} · ${done}/${total} tasks · ${activity}`;
};

const BoardHeader = ({ run, cwd, dispatches, projectRuns, archivedRuns, onPatchOrchTile, onNewBoard, onChanged, coordinatorCostUsd, costByRole, costByModel }: BoardHeaderProps) => {
  const [switcherOpen, setSwitcherOpen] = React.useState(false);
  const [archivedOpen, setArchivedOpen] = React.useState(false);
  const [renaming, setRenaming] = React.useState(false);
  const [renameValue, setRenameValue] = React.useState('');
  const [confirming, setConfirming] = React.useState<'close' | 'delete' | null>(null);
  const [headerError, setHeaderError] = React.useState<string | null>(null);
  const [breakdownOpen, setBreakdownOpen] = React.useState(false);

  const { agents } = useAgents();
  const coordinatorAgent = agentForTile(agents, run.coordinatorTile);
  const candidates = coordinatorCandidates(agents);
  const headerMainRef = React.useRef<HTMLDivElement>(null);
  const metaRef = React.useRef<HTMLDivElement>(null);

  const canPauseResume = run.status === 'active' || run.status === 'paused';
  const cost = totalCost(dispatches);
  const elapsed = formatDuration(run.createdAt);
  const sortedRuns = sortBoardsByState(projectRuns);
  const currentSummary = projectRuns.find((s) => s.run.id === run.id) ?? archivedRuns.find((s) => s.run.id === run.id);
  const headerState = currentSummary ? boardStateOf(currentSummary) : boardStateFromStatus(run.status);

  const hasBreakdown =
    !!(costByRole && Object.keys(costByRole).length > 0) ||
    !!(costByModel && Object.keys(costByModel).length > 0) ||
    coordinatorCostUsd != null;

  const totalReported = costByRole ? Object.values(costByRole).reduce((s, e) => s + e.reported, 0) : 0;

  React.useEffect(() => {
    if (!switcherOpen) return;
    const onDown = (e: MouseEvent) => {
      if (!headerMainRef.current?.contains(e.target as Node)) setSwitcherOpen(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setSwitcherOpen(false);
    };
    window.addEventListener('mousedown', onDown, true);
    window.addEventListener('keydown', onKey, true);
    return () => {
      window.removeEventListener('mousedown', onDown, true);
      window.removeEventListener('keydown', onKey, true);
    };
  }, [switcherOpen]);

  React.useEffect(() => {
    if (!breakdownOpen) return;
    const onDown = (e: MouseEvent) => {
      if (!metaRef.current?.contains(e.target as Node)) setBreakdownOpen(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setBreakdownOpen(false);
    };
    window.addEventListener('mousedown', onDown, true);
    window.addEventListener('keydown', onKey, true);
    return () => {
      window.removeEventListener('mousedown', onDown, true);
      window.removeEventListener('keydown', onKey, true);
    };
  }, [breakdownOpen]);

  const handleSwitchTo = (id: string) => {
    setSwitcherOpen(false);
    onPatchOrchTile({ runId: id });
    setProjectLastBoard(cwd, id);
  };

  const handleNewBoardNav = () => {
    setSwitcherOpen(false);
    onNewBoard();
  };

  const handleArchiveBoard = () => {
    setSwitcherOpen(false);
    setHeaderError(null);
    archiveRun(run.id)
      .then(() => {
        if (getProjectLastBoard(cwd) === run.id) forgetProjectBoard(run.id);
        onPatchOrchTile({ runId: '' });
      })
      .catch((err) => setHeaderError(err instanceof Error ? err.message : String(err)));
  };

  const handleRestore = (id: string) => {
    setHeaderError(null);
    unarchiveRun(id)
      .then(onChanged)
      .catch((err) => setHeaderError(err instanceof Error ? err.message : String(err)));
  };

  const handleArchivedToggle = () => setArchivedOpen((v) => !v);

  const handleRenameStart = () => {
    setRenameValue(run.title);
    setRenaming(true);
  };

  const handleRenameSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    if (!renameValue.trim()) {
      setRenaming(false);
      return;
    }
    setHeaderError(null);
    updateRun(run.id, renameValue.trim())
      .then(onChanged)
      .catch((err) => setHeaderError(err instanceof Error ? err.message : String(err)))
      .finally(() => setRenaming(false));
  };

  const handleRenameKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === 'Escape') setRenaming(false);
  };

  const handlePauseResume = () => {
    const next = run.status === 'paused' ? 'active' : 'paused';
    setHeaderError(null);
    setRunStatus(run.id, next)
      .then(onChanged)
      .catch((err) => setHeaderError(err instanceof Error ? err.message : String(err)));
  };

  const handleCloseClick = () => {
    if (canPauseResume) {
      setConfirming('close');
      return;
    }
    onPatchOrchTile({ runId: '' });
  };

  const handleDeleteClick = () => setConfirming('delete');
  const handleConfirmCancel = () => setConfirming(null);

  const closeRun = () =>
    setRunStatus(run.id, 'cancelled').then(() => onPatchOrchTile({ runId: '' }));

  const removeRun = () =>
    deleteRun(run.id).then(() => {
      forgetProjectBoard(run.id);
      onPatchOrchTile({ runId: '' });
    });

  const handleConfirm = () => {
    setHeaderError(null);
    const action = confirming === 'delete' ? removeRun : closeRun;
    action()
      .catch((err) => setHeaderError(err instanceof Error ? err.message : String(err)))
      .finally(() => setConfirming(null));
  };

  const handleDetachCoordinator = () => {
    setHeaderError(null);
    const detach = coordinatorAgent ? coordinateRun(coordinatorAgent.name, run.id, false) : setRunCoordinator(run.id, null);
    detach
      .then(onChanged)
      .catch((err) => setHeaderError(err instanceof Error ? err.message : String(err)));
  };

  const handlePickCoordinator = (e: React.ChangeEvent<HTMLSelectElement>) => {
    const name = e.target.value;
    if (!name) return;
    setHeaderError(null);
    coordinateRun(name, run.id, true)
      .then(onChanged)
      .catch((err) => setHeaderError(err instanceof Error ? err.message : String(err)));
  };

  const handleAutonomyChange = (next: Autonomy) => {
    setHeaderError(null);
    return setRunAutonomy(run.id, next)
      .then(onChanged)
      .catch((err) => {
        setHeaderError(err instanceof Error ? err.message : String(err));
        throw err;
      });
  };

  const handleRenameChange =(e: React.ChangeEvent<HTMLInputElement>) => setRenameValue(e.target.value);
  const handleSwitcherToggle = () => setSwitcherOpen((v) => !v);
  const handleCostClick = () => setBreakdownOpen((v) => !v);

  return (
    <>
      <div className={styles.header}>
        <div className={styles.headerMain} ref={headerMainRef}>
          {renaming ? (
            <form onSubmit={handleRenameSubmit}>
              <input
                autoFocus
                type="text"
                value={renameValue}
                className={styles.renameInput}
                onChange={handleRenameChange}
                onBlur={handleRenameSubmit}
                onKeyDown={handleRenameKeyDown}
              />
            </form>
          ) : (
            <button type="button" className={styles.switcherBtn} onClick={handleSwitcherToggle}>
              <span className={styles.runStatusDot} data-state={headerState} />
              <span className={styles.switcherTitle}>{run.title}</span>
              <ChevronDown size={12} strokeWidth={2} className={styles.switcherCaret} />
            </button>
          )}

          {run.archivedAt != null && !renaming && <span className={styles.archivedBadge}>Archived</span>}

          {switcherOpen && (
            <div className={styles.switcherMenu}>
              {sortedRuns.map((s) => (
                <button
                  key={s.run.id}
                  type="button"
                  className={styles.switcherItem}
                  data-active={s.run.id === run.id ? '' : undefined}
                  onClick={() => handleSwitchTo(s.run.id)}
                >
                  <span className={styles.switcherItemDot} data-state={boardStateOf(s)} />
                  <span className={styles.switcherItemBody}>
                    <span className={styles.switcherItemTitle}>{s.run.title}</span>
                    <span className={styles.switcherItemMeta}>{boardRowMeta(s)}</span>
                  </span>
                </button>
              ))}
              {run.archivedAt == null && (
                <>
                  <div className={styles.switcherDivider} />
                  <button type="button" className={styles.archiveBtn} onClick={handleArchiveBoard}>
                    Archive board
                  </button>
                </>
              )}
              {archivedRuns.length > 0 && (
                <>
                  <div className={styles.switcherDivider} />
                  <button type="button" className={styles.archivedToggle} onClick={handleArchivedToggle}>
                    <span>Archived ({archivedRuns.length})</span>
                    <ChevronDown size={11} strokeWidth={2} className={`${styles.archivedCaret} ${archivedOpen ? styles.caretOpen : ''}`} />
                  </button>
                  {archivedOpen &&
                    archivedRuns.map((s) => (
                      <div key={s.run.id} className={styles.archivedItem}>
                        <button type="button" className={styles.archivedItemMain} onClick={() => handleSwitchTo(s.run.id)}>
                          <span className={styles.switcherItemDot} data-state={boardStateOf(s)} />
                          <span className={styles.switcherItemBody}>
                            <span className={styles.switcherItemTitle}>{s.run.title}</span>
                            <span className={styles.switcherItemMeta}>{boardRowMeta(s)}</span>
                          </span>
                        </button>
                        <button type="button" className={styles.restoreBtn} onClick={() => handleRestore(s.run.id)}>
                          Restore
                        </button>
                      </div>
                    ))}
                </>
              )}
              <button type="button" className={styles.newBoardBtn} onClick={handleNewBoardNav}>
                <Plus size={12} strokeWidth={2} />
                New board
              </button>
            </div>
          )}

          {!renaming && (
            <span className={styles.integrationLabel} title={INTEGRATION_HINT}>
              <GitBranch size={11} strokeWidth={1.75} />
              <span className={styles.integrationName}>{integrationBranchName(run.id)}</span>
            </span>
          )}

          {run.coordinatorTile && !renaming && (
            <span className={styles.coordinatorLabel}>
              {coordinatorAgent ? (
                <>
                  <span className={styles.coordinatorDot} data-kind={statusToDotKind(coordinatorAgent.status)} />
                  {coordinatorAgent.name}
                </>
              ) : 'Coordinated'}
              <button type="button" title="Detach coordinator" className={styles.coordinatorDetach} onClick={handleDetachCoordinator}>
                <X size={10} strokeWidth={2} />
              </button>
            </span>
          )}
        </div>

        {!run.coordinatorTile && !renaming && canPauseResume && candidates.length > 0 && (
          <select className={styles.coordinatorPicker} value="" aria-label="Coordinator agent" onChange={handlePickCoordinator}>
            <option value="">Coordinator...</option>
            {candidates.map((a) => (
              <option key={a.id} value={a.name}>{a.name}</option>
            ))}
          </select>
        )}

        <div className={styles.runMeta} ref={metaRef}>
          {cost != null && (
            hasBreakdown
              ? <button type="button" className={styles.costBtn} onClick={handleCostClick}>${cost.toFixed(2)}</button>
              : <span>${cost.toFixed(2)}</span>
          )}
          <span>{elapsed}</span>
          {breakdownOpen && (
            <div className={styles.breakdown}>
              {costByRole && Object.keys(costByRole).length > 0 && (
                <div className={styles.breakdownSection}>
                  <span className={styles.breakdownLabel}>By role</span>
                  {Object.entries(costByRole).map(([role, e]) => (
                    <div key={role} className={styles.breakdownRow}>
                      <span className={styles.breakdownKey}>{role}</span>
                      <span className={styles.breakdownVal}>${e.usd.toFixed(4)}</span>
                      <span className={styles.breakdownSub}>{e.reported}/{e.dispatches}</span>
                    </div>
                  ))}
                </div>
              )}
              {costByModel && Object.keys(costByModel).length > 0 && (
                <div className={styles.breakdownSection}>
                  <span className={styles.breakdownLabel}>By model</span>
                  {Object.entries(costByModel).map(([model, e]) => (
                    <div key={model} className={styles.breakdownRow}>
                      <span className={styles.breakdownKey}>{model}</span>
                      <span className={styles.breakdownVal}>${e.usd.toFixed(4)}</span>
                      <span className={styles.breakdownSub}>{e.reported}/{e.dispatches}</span>
                    </div>
                  ))}
                </div>
              )}
              {coordinatorCostUsd != null && (
                <div className={styles.breakdownSection}>
                  <div className={styles.breakdownRow}>
                    <span className={styles.breakdownKey}>Coordinator</span>
                    <span className={styles.breakdownVal}>${coordinatorCostUsd.toFixed(4)}</span>
                  </div>
                </div>
              )}
              {dispatches.length > 0 && (
                <div className={styles.breakdownCoverage}>
                  {totalReported}/{dispatches.length} dispatches reported
                </div>
              )}
              <div className={styles.breakdownNote}>Reported by agents (API-equivalent), not billed on subscriptions.</div>
            </div>
          )}
        </div>

        <AutonomyToggles autonomy={run.autonomy} onChange={handleAutonomyChange} />

        {!confirming && (
          <div className={styles.headerActions}>
            {run.archivedAt != null && (
              <button type="button" className={styles.headerBtn} onClick={() => handleRestore(run.id)}>
                Restore
              </button>
            )}
            {!renaming && (
              <button type="button" className={styles.headerBtn} title="Rename" onClick={handleRenameStart}>
                Rename
              </button>
            )}
            {canPauseResume && (
              <button type="button" className={styles.headerBtn} onClick={handlePauseResume}>
                {run.status === 'paused' ? (
                  <><Play size={11} strokeWidth={2} />Resume</>
                ) : (
                  <><Pause size={11} strokeWidth={2} />Pause</>
                )}
              </button>
            )}
            <button
              type="button"
              title={canPauseResume ? 'Close board (cancels queued and running tasks)' : 'Close board'}
              className={`${styles.headerBtn} ${styles.headerBtnDanger}`}
              onClick={handleCloseClick}
            >
              <X size={11} strokeWidth={2} />
              Close
            </button>
            <button
              type="button"
              title="Delete board and its history"
              className={`${styles.headerBtn} ${styles.headerBtnDanger}`}
              onClick={handleDeleteClick}
            >
              <Trash2 size={11} strokeWidth={2} />
              Delete
            </button>
          </div>
        )}

        {confirming && (
          <div className={styles.confirmClose}>
            <span className={styles.confirmMsg}>
              {confirming === 'delete' ? 'Delete board? This cannot be undone.' : 'Close board?'}
            </span>
            <button type="button" className={`${styles.headerBtn} ${styles.headerBtnDanger}`} onClick={handleConfirm}>Yes</button>
            <button type="button" className={styles.headerBtn} onClick={handleConfirmCancel}>No</button>
          </div>
        )}
      </div>

      {run.coordinatorWait && (
        <div className={styles.coordinatorBanner}>
          {run.coordinatorWait.resetAt != null
            ? `Coordinator blocked until ${formatClock(run.coordinatorWait.resetAt)}`
            : 'Coordinator blocked'}
        </div>
      )}

      {headerError && <div className={styles.headerError}>{headerError}</div>}
    </>
  );
};

export default BoardHeader;
