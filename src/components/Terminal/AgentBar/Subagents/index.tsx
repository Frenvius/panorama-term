import type { Subagent } from '~/domain/interfaces/pty.interface';

import React from 'react';

import { formatElapsed } from '~/usecase/util/elapsed';

import styles from './styles.module.scss';

interface SubagentsProps {
  agents: Subagent[];
  viewing: string;
  onView?: (agentId: string) => void;
}

const Subagents = ({ agents, viewing, onView }: SubagentsProps) => {
  const [now, setNow] = React.useState(Date.now);

  React.useEffect(() => {
    const id = window.setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(id);
  }, []);

  const renderAgent = (agent: Subagent) => (
    <>
      <span className={styles.dot} data-status={agent.status} title={agent.status} />
      {agent.type && <span className={styles.type}>{agent.type}</span>}
      <span className={styles.desc}>{agent.description}</span>
      {agent.tool && <span className={styles.tool}>{agent.tool}</span>}
      <span className={styles.elapsed}>{agent.startedAt ? formatElapsed(now - agent.startedAt) : ''}</span>
    </>
  );

  return (
    <div className={styles.list} aria-label="Subagents">
      {onView && (
        <button
          type="button"
          className={styles.row}
          onClick={() => onView?.('')}
          aria-pressed={!viewing}
          title="Main conversation"
        >
          <span className={styles.dot} data-status="main" />
          <span className={styles.type}>main</span>
        </button>
      )}
      {agents.map((agent) =>
        onView ? (
          <button
            key={agent.id}
            type="button"
            className={styles.row}
            onClick={() => onView?.(agent.id)}
            aria-pressed={agent.id === viewing}
            title={agent.id === viewing ? 'Back to main conversation' : 'Show transcript'}
          >
            {renderAgent(agent)}
          </button>
        ) : (
          <div key={agent.id} className={`${styles.row} ${styles.rowStatic}`}>
            {renderAgent(agent)}
          </div>
        )
      )}
    </div>
  );
};

export default Subagents;
