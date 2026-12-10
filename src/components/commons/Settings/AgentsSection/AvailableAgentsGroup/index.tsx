import Row from '~/components/commons/Settings/Row';
import AgentLogo from '~/components/commons/AgentLogo';
import Group from '~/components/commons/Settings/Group';
import Switch from '~/components/commons/Settings/Switch';
import { orchSettingsActions, useOrchSettings } from '~/usecase/hooks/useOrchSettings';

const AvailableAgentsGroup = () => {
  const { settings, agents, loading } = useOrchSettings();

  const toggleAgent = (id: string) => {
    if (!settings) return;
    const hidden = settings.hiddenAgents.includes(id)
      ? settings.hiddenAgents.filter((a) => a !== id)
      : [...settings.hiddenAgents, id];
    void orchSettingsActions.updateSettings({ hiddenAgents: hidden });
  };

  if (loading && !settings) {
    return (
      <Group label="Available agents">
        <Row label="Loading..." />
      </Group>
    );
  }

  if (!settings) return null;

  const builtinAgents = agents.filter((a) => a.kind === 'builtin');

  if (builtinAgents.length === 0) return null;

  return (
    <Group label="Available agents">
      {builtinAgents.map((a) => {
        const handleToggle = () => toggleAgent(a.id);
        return (
          <Row
            key={a.id}
            settingId={a === builtinAgents[0] ? 'agents.available' : undefined}
            label={a.label}
            icon={<AgentLogo agent={a.id} />}
            description={a.available ? undefined : 'Not found in PATH.'}
          >
            <Switch checked={!settings.hiddenAgents.includes(a.id)} onChange={handleToggle} label={a.label} />
          </Row>
        );
      })}
    </Group>
  );
};

export default AvailableAgentsGroup;
