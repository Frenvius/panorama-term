import type { AgentBarProps } from './types';
import type { PromptEditorController } from '~/usecase/hooks/usePromptEditor';

import React from 'react';

import PromptBar from '~/components/commons/PromptBar';
import { useAgentBarSource } from '~/usecase/hooks/useAgentBarSource';
import AccountMenu from './AccountMenu';
import OrchChip from './OrchChip';
import OrchToggle from './OrchToggle';
import PiActions from './PiActions';

const AgentBar = (props: AgentBarProps) => {
  const controllerRef = React.useRef<PromptEditorController | null>(null);
  const { source, visible, agentType, piModels, parsedModel, effort, structuredEfforts, contextWindow, pickPi, pickKimi } =
    useAgentBarSource({ ...props, controllerRef });

  if (!visible) return null;

  const actionsInline = agentType === 'claude' ? <OrchToggle tileId={props.tileId} cwd={props.cwd} /> : null;

  const actionsExtra =
    agentType === 'pi' || agentType === 'kimi' ? (
      <PiActions
        models={piModels}
        model={parsedModel}
        effort={effort}
        efforts={structuredEfforts}
        contextWindow={contextWindow}
        onPick={agentType === 'kimi' ? pickKimi : pickPi}
      />
    ) : null;

  const footerExtra =
    agentType === 'claude' || agentType === 'codex' || agentType === 'antigravity' ? (
      <>
        {agentType === 'claude' && <OrchChip tileId={props.tileId} />}
        <AccountMenu tileId={props.tileId} agent={agentType} />
      </>
    ) : null;

  return (
    <PromptBar
      source={source}
      controllerRef={controllerRef}
      actionsInline={actionsInline}
      actionsExtra={actionsExtra}
      footerExtra={footerExtra}
      active={props.active}
    />
  );
};

export default AgentBar;