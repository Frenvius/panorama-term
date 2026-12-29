import React from 'react';

import { getSetting, setSetting } from '~/adapter/settings/settings.client';
import { loadRemoteControl, saveRemoteControl } from '~/usecase/util/remoteControl';
import { USAGE_PROVIDERS, IDLE_COMPACTION_KEY, CHAT_COPY_ON_SELECT_KEY } from '~/usecase/util/constants';
import { PROVIDER_NAMES } from '~/components/commons/StatusBar/constants';
import { useMemoryVisible, toggleMemoryVisible } from '~/usecase/hooks/useMemoryVisible';
import { useUsageProviders, toggleUsageProvider } from '~/usecase/hooks/useUsageProviders';
import { setProviderHidden, getSeenProviders, getHiddenProviders } from '~/usecase/util/agentProviders';
import Group from '~/components/commons/Settings/Group';
import Row from '~/components/commons/Settings/Row';
import Switch from '~/components/commons/Settings/Switch';
import Select from '~/components/commons/Settings/Select';
import Segmented from '~/components/commons/Settings/Segmented';
import { useChatWidth, setChatWidth, type ChatWidth } from '~/usecase/util/chatWidth';
import { useChatAppearance, setChatAppearance, type ChatAppearance } from '~/usecase/util/chatAppearance';
import {
  type TasksOpen,
  type TasksLink,
  type TasksDetail,
  getTasksOpen,
  getTasksLink,
  getTasksAuto,
  getTasksDetail,
  setTasksOpen,
  setTasksLink,
  setTasksAuto,
  setTasksDetail
} from '~/usecase/util/bgTasks';
import ProvidersGroup from './ProvidersGroup';
import AvailableAgentsGroup from './AvailableAgentsGroup';

const CHAT_APPEARANCE_OPTIONS: { value: ChatAppearance; label: string }[] = [
  { value: 'detailed', label: 'Detailed' },
  { value: 'chat', label: 'Chat' }
];

const CHAT_APPEARANCE_DESC: Record<ChatAppearance, string> = {
  detailed: 'Every tool call, command and diff is shown as it happens.',
  chat: 'Messages as bubbles, with the agent\'s work folded under each reply.'
};

const CHAT_WIDTH_OPTIONS: { value: ChatWidth; label: string }[] = [
  { value: 'centered', label: 'Centered' },
  { value: 'full', label: 'Full width' }
];

const TASKS_OPEN_OPTIONS: { value: TasksOpen; label: string }[] = [
  { value: 'inline', label: 'In the agent bar' },
  { value: 'auto', label: 'Tile, first free side' },
  { value: 'right', label: 'Tile on the right' },
  { value: 'left', label: 'Tile on the left' },
  { value: 'above', label: 'Tile above' },
  { value: 'below', label: 'Tile below' }
];

const TASKS_LINK_OPTIONS: { value: TasksLink; label: string }[] = [
  { value: 'dashed', label: 'Dashed' },
  { value: 'solid', label: 'Solid' },
  { value: 'highlight', label: 'Highlighted' },
  { value: 'none', label: 'None' }
];

const TASKS_DETAIL_OPTIONS: { value: TasksDetail; label: string }[] = [
  { value: 'compact', label: 'Compact' },
  { value: 'normal', label: 'Normal' },
  { value: 'full', label: 'Full' }
];

const AgentsSection = () => {
  const [copyOnSelect, setCopyOnSelect] = React.useState(() => getSetting(CHAT_COPY_ON_SELECT_KEY, true));
  const [idleCompact, setIdleCompact] = React.useState(() => getSetting(IDLE_COMPACTION_KEY, true));
  const [remoteControl, setRemoteControl] = React.useState<boolean | null>(null);
  const [providers] = React.useState(getSeenProviders);
  const [hiddenProviders, setHiddenProviders] = React.useState(getHiddenProviders);
  const usageProviders = useUsageProviders();
  const memoryVisible = useMemoryVisible();
  const [tasksOpen, setOpen] = React.useState(getTasksOpen);
  const [tasksLink, setLink] = React.useState(getTasksLink);
  const [tasksAuto, setAuto] = React.useState(getTasksAuto);
  const [tasksDetail, setDetail] = React.useState(getTasksDetail);
  const chatAppearance = useChatAppearance();
  const chatWidth = useChatWidth();

  React.useEffect(() => {
    let active = true;
    loadRemoteControl()
      .then((enabled) => {
        if (active) setRemoteControl(enabled);
      })
      .catch((error) => console.error('Could not load Remote Control', error));
    return () => {
      active = false;
    };
  }, []);

  const toggleRemoteControl = () => {
    const next = !remoteControl;
    setRemoteControl(next);
    saveRemoteControl(next).catch((error) => {
      console.error('Could not save Remote Control', error);
      setRemoteControl(!next);
    });
  };

  const toggleTasksAuto = () => {
    setAuto(!tasksAuto);
    setTasksAuto(!tasksAuto);
  };

  const pickTasksDetail = (value: string) => {
    setDetail(value as TasksDetail);
    setTasksDetail(value as TasksDetail);
  };

  const pickTasksOpen = (value: string) => {
    setOpen(value as TasksOpen);
    setTasksOpen(value as TasksOpen);
  };

  const pickTasksLink = (value: string) => {
    setLink(value as TasksLink);
    setTasksLink(value as TasksLink);
  };

  const pickChatAppearance = (value: string) => setChatAppearance(value === 'chat' ? 'chat' : 'detailed');

  const pickChatWidth = (value: string) => setChatWidth(value === 'full' ? 'full' : 'centered');

  const toggleCopyOnSelect = () => {
    const next = !copyOnSelect;
    setCopyOnSelect(next);
    void setSetting(CHAT_COPY_ON_SELECT_KEY, next);
  };

  const toggleIdleCompact = () => {
    const next = !idleCompact;
    setIdleCompact(next);
    void setSetting(IDLE_COMPACTION_KEY, next);
  };

  const toggleProvider = (provider: string) => {
    const hidden = !hiddenProviders.includes(provider);
    setProviderHidden(provider, hidden);
    setHiddenProviders(getHiddenProviders());
  };

  return (
    <>
      <ProvidersGroup />
      <AvailableAgentsGroup />
      <Group label="Model picker">
        {providers.length === 0 ? (
          <Row settingId="agents.modelPicker" label="No providers seen yet" description="Open a terminal running an agent that reports its models." />
        ) : (
          providers.map((provider) => {
            const handleToggle = () => toggleProvider(provider);
            return (
              <Row key={provider} label={provider} description="List this provider's models in the model picker.">
                <Switch
                  checked={!hiddenProviders.includes(provider)}
                  onChange={handleToggle}
                  label={provider}
                />
              </Row>
            );
          })
        )}
      </Group>
      <Group label="Status bar usage">
        {USAGE_PROVIDERS.map((provider, i) => {
          const handleToggle = () => toggleUsageProvider(provider);
          return (
            <Row
              key={provider}
              settingId={i === 0 ? 'agents.usage' : undefined}
              label={PROVIDER_NAMES[provider]}
              description="Show this provider's usage limits in the status bar."
            >
              <Switch checked={usageProviders.includes(provider)} onChange={handleToggle} label={PROVIDER_NAMES[provider]} />
            </Row>
          );
        })}
        <Row settingId="agents.memory" label="Memory" description="Show Panorama and system memory in the status bar.">
          <Switch checked={memoryVisible} onChange={toggleMemoryVisible} label="Memory" />
        </Row>
      </Group>
      <Group label="Chat">
        <Row settingId="agents.chatAppearance" label="Transcript style" description={CHAT_APPEARANCE_DESC[chatAppearance]}>
          <Segmented options={CHAT_APPEARANCE_OPTIONS} value={chatAppearance} onChange={pickChatAppearance} label="Transcript style" />
        </Row>
        <Row
          settingId="agents.chatWidth"
          label="Default width"
          description="Applies to every chat, except those whose width you changed with the button in the chat header."
        >
          <Segmented options={CHAT_WIDTH_OPTIONS} value={chatWidth} onChange={pickChatWidth} label="Default chat width" />
        </Row>
        <Row settingId="agents.copyOnSelect" label="Copy on select" description="Automatically copy text you select in a chat transcript.">
          <Switch checked={copyOnSelect} onChange={toggleCopyOnSelect} label="Copy on select" />
        </Row>
      </Group>
      <Group label="Claude Code">
        <Row
          settingId="agents.idleCompaction"
          label="Idle compaction"
          description="Compact conversations over 200K tokens after about an hour idle, before the prompt cache expires."
        >
          <Switch checked={idleCompact} onChange={toggleIdleCompact} label="Idle compaction" />
        </Row>
        <Row
          settingId="agents.remoteControl"
          label="Remote Control"
          description="Make every open Claude chat available on claude.ai/code and in the Claude app. Needs a claude.ai login. Turning it off disconnects open chats."
          disabled={remoteControl === null}
        >
          <Switch
            checked={remoteControl ?? false}
            onChange={toggleRemoteControl}
            label="Remote Control"
            disabled={remoteControl === null}
          />
        </Row>
      </Group>
      <Group label="Background tasks">
        <Row
          settingId="agents.tasksOpen"
          label="Open"
          description="Where the tasks chip shows what the agent runs: subagents, background shells and monitors, and other agent CLIs such as Codex. A tile can be moved, resized and closed."
        >
          <Select options={TASKS_OPEN_OPTIONS} value={tasksOpen} onChange={pickTasksOpen} />
        </Row>
        <Row
          settingId="agents.tasksAuto"
          label="Open automatically"
          description="Open the tile beside the terminal when a task starts, without taking focus."
          disabled={tasksOpen === 'inline'}
        >
          <Switch checked={tasksAuto} onChange={toggleTasksAuto} label="Open automatically" disabled={tasksOpen === 'inline'} />
        </Row>
        <Row
          settingId="agents.tasksDetail"
          label="Detail"
          description="Compact: title, status and time. Normal: plus what each task is doing now. Full: every running task expanded with its live output, Codex reasoning included."
          disabled={tasksOpen === 'inline'}
        >
          <Select options={TASKS_DETAIL_OPTIONS} value={tasksDetail} onChange={pickTasksDetail} disabled={tasksOpen === 'inline'} />
        </Row>
        <Row settingId="agents.tasksLink" label="Link" description="Line between the terminal and its tasks tile." disabled={tasksOpen === 'inline'}>
          <Select options={TASKS_LINK_OPTIONS} value={tasksLink} onChange={pickTasksLink} disabled={tasksOpen === 'inline'} />
        </Row>
      </Group>
    </>
  );
};

export default AgentsSection;
