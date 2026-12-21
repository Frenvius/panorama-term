import type { Effort, Role, OrchestrateHint, RoleChains } from '~/domain/interfaces/orch.interface';

import React from 'react';
import { RefreshCw } from 'lucide-react';

import { listRuns } from '~/adapter/orch/orch.client';
import { ROLES, ROLE_META } from '~/usecase/util/orch';
import { expiredArchivedBoards } from '~/usecase/util/boardProject';
import { useOrchModelStatus } from '~/usecase/hooks/useOrchModelStatus';
import { orchSettingsActions, useOrchSettings } from '~/usecase/hooks/useOrchSettings';
import Group from '~/components/commons/Settings/Group';
import Row from '~/components/commons/Settings/Row';
import Button from '~/components/commons/Settings/Button';
import Segmented from '~/components/commons/Settings/Segmented';
import Select from '~/components/commons/Settings/Select';
import Switch from '~/components/commons/Settings/Switch';
import ConfirmDialog from '~/components/commons/Settings/ConfirmDialog';
import ModelStatus from './ModelStatus';
import ModelHistory from './ModelHistory';
import RoleChainEditor from './RoleChainEditor';
import styles from './styles.module.scss';

const HINT_OPTIONS = [
  { value: 'off', label: 'Off' },
  { value: 'suggest', label: 'Suggest' },
  { value: 'auto', label: 'Auto' }
];

const HINT_DESCRIPTIONS: Record<OrchestrateHint, string> = {
  off: 'No orchestration hint is injected.',
  auto: 'Agents orchestrate large work without asking.',
  suggest: 'Agents propose orchestrating large work and wait for your approval.'
};

const NEVER = 'never';
const RETENTION_DAYS = [7, 14, 30, 60, 90, 180, 365];

interface PendingRetention {
  days: number;
  count: number;
}

const retentionOptions = (current: number | null) => {
  const days = current == null || RETENTION_DAYS.includes(current) ? RETENTION_DAYS : [...RETENTION_DAYS, current].sort((a, b) => a - b);
  return [{ value: NEVER, label: 'Never' }, ...days.map((d) => ({ value: String(d), label: `After ${d} day${d === 1 ? '' : 's'}` }))];
};

const OrchestrationSection = () => {
  const [pendingRetention, setPendingRetention] = React.useState<PendingRetention | null>(null);
  const [retentionError, setRetentionError] = React.useState<string | null>(null);
  const { settings, agents, loading, refreshingModels } = useOrchSettings();
  const { candidates, metrics, clear: clearCandidateState } = useOrchModelStatus();

  const saveRoleChain = (role: Role, chain: string[]) => {
    const roles = { [role]: chain } as Partial<RoleChains>;
    void orchSettingsActions.updateSettings({ roles });
  };

  const saveRoleEffort = (role: Role, entry: string, effort: Effort | null) => {
    void orchSettingsActions.updateSettings({ roleEfforts: { [role]: { [entry]: effort } } });
  };

  const setOrchestrateHint = (hint: string) => {
    void orchSettingsActions.updateSettings({ orchestrateHint: hint as OrchestrateHint });
  };

  const toggleShowWorkerTiles = () => {
    if (!settings) return;
    void orchSettingsActions.updateSettings({ showWorkerTiles: !settings.showWorkerTiles });
  };

  const saveRetention = (days: number | null) => {
    void orchSettingsActions.updateSettings({ deleteArchivedAfterDays: days });
  };

  const chooseRetention = (value: string) => {
    setRetentionError(null);
    if (value === NEVER) {
      saveRetention(null);
      return;
    }
    const days = Number(value);
    listRuns()
      .then(({ runs }) => {
        const count = expiredArchivedBoards(runs, days, Date.now()).length;
        if (count > 0) setPendingRetention({ days, count });
        else saveRetention(days);
      })
      .catch((err) => setRetentionError(err instanceof Error ? err.message : String(err)));
  };

  const confirmRetention = () => {
    if (pendingRetention) saveRetention(pendingRetention.days);
    setPendingRetention(null);
  };

  const cancelRetention = () => setPendingRetention(null);

  if (loading && !settings) {
    return (
      <Group label="Runs">
        <Row label="Loading..." />
      </Group>
    );
  }

  if (!settings) {
    return (
      <Group label="Runs">
        <Row label="Unable to load settings." description="Is the brain running?" />
      </Group>
    );
  }

  const hint = settings.orchestrateHint ?? 'suggest';
  const retention = settings.deleteArchivedAfterDays ?? null;

  return (
    <>
      {pendingRetention && (
        <ConfirmDialog
          danger
          title="Delete archived boards"
          confirmLabel="Delete"
          message={`${pendingRetention.count} board${pendingRetention.count === 1 ? ' was' : 's were'} archived more than ${pendingRetention.days} days ago and will be deleted within 5 minutes. This cannot be undone.`}
          onConfirm={confirmRetention}
          onCancel={cancelRetention}
        />
      )}
      <Group label="Runs">
        <Row
          settingId="orchestration.workerTiles"
          label="Open worker tiles automatically"
          description="Off: workers run in the background; open one from the run board."
        >
          <Switch checked={settings.showWorkerTiles} onChange={toggleShowWorkerTiles} label="Open worker tiles automatically" />
        </Row>
        <Row
          settingId="orchestration.hint"
          label="Orchestrate hint"
          description={HINT_DESCRIPTIONS[hint]}
        >
          <Segmented options={HINT_OPTIONS} value={hint} onChange={setOrchestrateHint} label="Orchestrate hint" />
        </Row>
        <Row
          settingId="orchestration.deleteArchived"
          label="Delete archived boards"
          description={retentionError ?? 'How long to keep a board and its history after it is archived.'}
        >
          <Select options={retentionOptions(retention)} value={retention == null ? NEVER : String(retention)} onChange={chooseRetention} />
        </Row>
      </Group>
      <Group
        label="Roles"
        action={
          <Button
            size="sm"
            icon={RefreshCw}
            disabled={refreshingModels}
            busy={refreshingModels}
            busyLabel="Refreshing..."
            onClick={orchSettingsActions.refreshModels}
          >
            Refresh models
          </Button>
        }
      >
        {ROLES.map((role) => {
          const handleChange = (chain: string[]) => saveRoleChain(role, chain);
          const handleEffortChange = (entry: string, effort: Effort | null) => saveRoleEffort(role, entry, effort);
          const chain = settings.roles?.[role] ?? [];
          const efforts = settings.roleEfforts?.[role] ?? {};
          return (
            <div key={role}>
              <Row
                settingId="orchestration.roles"
                label={ROLE_META[role].label}
                description={ROLE_META[role].description}
                stacked
              >
                <RoleChainEditor
                  role={role}
                  chain={chain}
                  efforts={efforts}
                  agents={agents}
                  onChange={handleChange}
                  onEffortChange={handleEffortChange}
                />
              </Row>
            </div>
          );
        })}
        <div className={styles.chainCaption}>
          Order is preference. Operational failures fall back down the list without spending attempts; quality failures move past the failed model.
        </div>
      </Group>
      <ModelStatus candidates={candidates} onClear={clearCandidateState} />
      <ModelHistory rows={metrics} />
    </>
  );
};

export default OrchestrationSection;
