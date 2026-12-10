import type { Effort, Role, OrchestrateHint, RoleChains } from '~/domain/interfaces/orch.interface';

import React from 'react';
import { RefreshCw } from 'lucide-react';

import { ROLES, ROLE_META } from '~/usecase/util/orch';
import { useOrchModelStatus } from '~/usecase/hooks/useOrchModelStatus';
import { orchSettingsActions, useOrchSettings } from '~/usecase/hooks/useOrchSettings';
import Group from '~/components/commons/Settings/Group';
import Row from '~/components/commons/Settings/Row';
import Button from '~/components/commons/Settings/Button';
import Segmented from '~/components/commons/Settings/Segmented';
import Switch from '~/components/commons/Settings/Switch';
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

const OrchestrationSection = () => {
  const { settings, agents, loading, refreshingModels } = useOrchSettings();
  const [retentionDraft, setRetentionDraft] = React.useState<string | null>(null);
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

  const commitRetention = () => {
    const draft = retentionDraft;
    setRetentionDraft(null);
    if (!settings || draft == null || !draft.trim()) return;
    const days = Math.round(Number(draft));
    if (!Number.isFinite(days)) return;
    const clamped = Math.min(365, Math.max(1, days));
    if (clamped !== settings.archiveRetentionDays) {
      void orchSettingsActions.updateSettings({ archiveRetentionDays: clamped });
    }
  };

  const handleRetentionChange = (e: React.ChangeEvent<HTMLInputElement>) => setRetentionDraft(e.target.value);
  const handleRetentionKeyDown = (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (e.key === 'Enter') commitRetention();
  };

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

  return (
    <>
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
          settingId="orchestration.archiveRetention"
          label="Delete archived boards after"
          description="Boards archived longer ago than this are deleted automatically."
        >
          <input
            className={styles.retentionInput}
            type="number"
            min={1}
            max={365}
            value={retentionDraft ?? String(settings.archiveRetentionDays ?? 14)}
            onChange={handleRetentionChange}
            onBlur={commitRetention}
            onKeyDown={handleRetentionKeyDown}
          />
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
