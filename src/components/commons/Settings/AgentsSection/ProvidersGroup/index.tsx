import type { OrchProvider } from '~/domain/interfaces/orch.interface';
import type { SaveProviderOpts } from '~/adapter/orch/orch.client';

import React from 'react';
import { Plus } from 'lucide-react';

import ProviderForm from './ProviderForm';
import styles from './styles.module.scss';
import Row from '~/components/commons/Settings/Row';
import Group from '~/components/commons/Settings/Group';
import Button from '~/components/commons/Settings/Button';
import ConfirmDialog from '~/components/commons/Settings/ConfirmDialog';
import { orchSettingsActions, useOrchSettings } from '~/usecase/hooks/useOrchSettings';

const ProvidersGroup = () => {
  const { settings, presets, loading } = useOrchSettings();
  const [editingProvider, setEditingProvider] = React.useState<OrchProvider | null | 'new'>(null);
  const [deleteTarget, setDeleteTarget] = React.useState<string | null>(null);

  const handleSaveProvider = (opts: SaveProviderOpts): Promise<void> =>
    orchSettingsActions.saveProvider(opts).then(() => setEditingProvider(null));

  const confirmDelete = (id: string) => setDeleteTarget(id);
  const cancelDelete = () => setDeleteTarget(null);

  const doDeleteProvider = (): Promise<void> => {
    if (!deleteTarget) return Promise.resolve();
    return orchSettingsActions.deleteProvider(deleteTarget).then(() => {
      setDeleteTarget(null);
      setEditingProvider(null);
    });
  };

  const handleDeleteProvider = (id: string): Promise<void> => {
    confirmDelete(id);
    return Promise.resolve();
  };

  const openAdd = () => setEditingProvider('new');
  const closeForm = () => setEditingProvider(null);

  if (loading && !settings) {
    return (
      <Group label="Providers">
        <Row label="Loading..." />
      </Group>
    );
  }

  if (!settings) return null;

  return (
    <>
      {deleteTarget && (
        <ConfirmDialog
          title="Delete provider"
          message="Delete this provider? The API key will be removed."
          confirmLabel="Delete"
          danger
          onConfirm={doDeleteProvider}
          onCancel={cancelDelete}
        />
      )}
      <Group
        label="Providers"
        action={
          <Button size="sm" icon={Plus} onClick={openAdd}>Add provider</Button>
        }
      >
        {settings.providers.length === 0 && editingProvider !== 'new' && (
          <Row settingId="agents.providers" label="No custom providers." description="Add one to use external Claude-compatible APIs." />
        )}
        {settings.providers.map((p) => {
          const handleRowClick = () => setEditingProvider(editingProvider !== 'new' && editingProvider?.id === p.id ? null : p);
          return (
            <React.Fragment key={p.id}>
              <div
                className={`${styles.providerRow} ${editingProvider && editingProvider !== 'new' && editingProvider.id === p.id ? styles.active : ''}`}
                onClick={handleRowClick}
              >
                <span className={`${styles.keyDot} ${p.hasKey ? styles.hasKey : ''}`} />
                <span className={styles.providerLabel}>{p.label}</span>
                <span className={styles.providerUrl}>{p.baseUrl}</span>
              </div>
              {editingProvider !== 'new' && editingProvider?.id === p.id && (
                <ProviderForm
                  presets={presets}
                  provider={p}
                  onSave={handleSaveProvider}
                  onDelete={handleDeleteProvider}
                  onCancel={closeForm}
                />
              )}
            </React.Fragment>
          );
        })}
        {editingProvider === 'new' && (
          <ProviderForm presets={presets} onSave={handleSaveProvider} onCancel={closeForm} />
        )}
      </Group>
    </>
  );
};

export default ProvidersGroup;
