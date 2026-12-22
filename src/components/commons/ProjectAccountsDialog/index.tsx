import type { AgentAccountKind } from '~/domain/interfaces/account.interface';
import type { SelectOption } from '~/components/commons/Settings/Select';

import { CircleAlert } from 'lucide-react';

import Dialog from '~/components/commons/Dialog';
import AgentLogo from '~/components/commons/AgentLogo';
import Select from '~/components/commons/Settings/Select';
import { useProjectAccounts } from '~/usecase/hooks/useProjectAccounts';
import { accountsOf, accountName, useAgentAccounts, agentAccountsActions } from '~/usecase/hooks/useAgentAccounts';

import styles from './styles.module.scss';

interface ProjectAccountsDialogProps {
  path: string;
  title: string;
  onClose: () => void;
}

const INHERIT = '';

const AGENTS: { agent: AgentAccountKind; label: string }[] = [
  { agent: 'claude', label: 'Claude Code' },
  { agent: 'codex', label: 'Codex' },
  { agent: 'antigravity', label: 'Antigravity' }
];

const ProjectAccountsDialog = ({ path, title, onClose }: ProjectAccountsDialogProps) => {
  const { accounts, defaults, error } = useAgentAccounts();
  const { project, error: projectError } = useProjectAccounts(path);
  const shownError = projectError ?? error;
  const agyPinned = !!(project?.own.antigravity ?? project?.inherited.antigravity);

  const inheritedSource = (agent: AgentAccountKind): string => {
    if (project?.inherited[agent]) return 'From parent folder';
    return agent === 'antigravity' ? 'No switching' : 'App default';
  };

  const inheritedOption = (agent: AgentAccountKind): SelectOption => {
    const id = project?.inherited[agent] ?? (agent === 'antigravity' ? null : defaults[agent]);
    const account = accountsOf(accounts, agent).find((a) => a.id === id);
    const fallback = agent === 'antigravity' ? 'Current account' : 'App default';
    return { value: INHERIT, label: account ? accountName(account) : fallback, secondary: inheritedSource(agent) };
  };

  const optionsFor = (agent: AgentAccountKind): SelectOption[] => [
    inheritedOption(agent),
    ...accountsOf(accounts, agent).map((account) => ({ value: account.id, label: accountName(account) }))
  ];

  const changeAccount = (agent: AgentAccountKind, id: string) => {
    void agentAccountsActions.setProjectDefault({ path, agent, id: id === INHERIT ? null : id });
  };

  return (
    <Dialog title="Default accounts" onClose={onClose}>
      <p className={styles.hint}>
        New terminals and chats in <strong className={styles.project}>{title}</strong> start with these accounts.
      </p>
      {shownError && (
        <p role="alert" className={styles.error}>
          <CircleAlert size={14} strokeWidth={1.75} className={styles.errorIcon} />
          {shownError}
        </p>
      )}
      <div className={styles.card}>
        {AGENTS.map(({ agent, label }) => {
          const own = project?.own[agent];
          return (
            <div key={agent} className={styles.row}>
              <span className={styles.logo}>
                <AgentLogo agent={agent} size={18} />
              </span>
              <div className={styles.text}>
                <span className={styles.label}>{label}</span>
                <span className={own ? styles.sourceOwn : styles.source}>{own ? 'This project' : inheritedSource(agent)}</span>
              </div>
              <div className={styles.control}>
                <Select
                  value={own ?? INHERIT}
                  disabled={!project}
                  options={optionsFor(agent)}
                  onChange={(id) => changeAccount(agent, id)}
                />
              </div>
            </div>
          );
        })}
      </div>
      {agyPinned && (
        <p className={styles.hint}>
          Antigravity allows one account at a time, so opening it here switches the account for the whole computer.
        </p>
      )}
    </Dialog>
  );
};

export default ProjectAccountsDialog;
