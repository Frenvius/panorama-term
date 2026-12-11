import type { ChatEffort, ChatProvider } from '~/domain/interfaces/chatSession.interface';
import type { ChatTileContext } from '../types';

import React from 'react';
import { Check, Search, Star } from 'lucide-react';

import { EFFORTS, PROVIDER_ICON, PROVIDER_LABEL, PROVIDER_ORDER } from '../constants';
import styles from './styles.module.scss';

interface ModelPickerProps {
  chat: ChatTileContext;
  onClose: () => void;
}

type PickerTab = 'favorites' | ChatProvider;

interface PickerRow {
  key: string;
  provider: ChatProvider;
  modelId: string | null;
  label: string;
}

const parseFavoriteKey = (key: string): { provider: ChatProvider; modelId: string | null } | null => {
  const index = key.indexOf(':');
  if (index <= 0) return null;
  const provider = key.slice(0, index);
  if (provider !== 'claude' && provider !== 'codex' && provider !== 'antigravity') return null;
  const modelId = key.slice(index + 1);
  return { provider, modelId: modelId === '' ? null : modelId };
};

const ModelPicker = ({ chat, onClose }: ModelPickerProps) => {
  const [tab, setTab] = React.useState<PickerTab>(chat.selection.provider);
  const [search, setSearch] = React.useState('');
  const [activeIndex, setActiveIndex] = React.useState(0);

  const modelLabel = (provider: ChatProvider, modelId: string | null): string => {
    if (modelId === null) return 'Default';
    return chat.catalog?.providers
      .find((p) => p.provider === provider)
      ?.models.find((m) => m.id === modelId)?.label ?? modelId;
  };

  const rows = React.useMemo<PickerRow[]>(() => {
    if (tab === 'favorites') {
      return chat.favorites
        .map((key) => {
          const parsed = parseFavoriteKey(key);
          if (!parsed) return null;
          return { key, provider: parsed.provider, modelId: parsed.modelId, label: modelLabel(parsed.provider, parsed.modelId) };
        })
        .filter((row): row is PickerRow => row !== null);
    }
    const provider = chat.catalog?.providers.find((p) => p.provider === tab);
    const defaultRow: PickerRow = { key: `${tab}:`, provider: tab, modelId: null, label: 'Default' };
    const modelRows = (provider?.models ?? []).map((model) => ({
      key: `${tab}:${model.id}`,
      provider: tab,
      modelId: model.id,
      label: model.label
    }));
    return [defaultRow, ...modelRows];
  }, [tab, chat.favorites, chat.catalog]);

  const filtered = React.useMemo(() => {
    const query = search.toLowerCase();
    return query ? rows.filter((row) => row.label.toLowerCase().includes(query)) : rows;
  }, [rows, search]);

  React.useEffect(() => {
    setActiveIndex(0);
  }, [tab, search]);

  const isSelected = (row: PickerRow): boolean =>
    chat.selection.provider === row.provider && (chat.selection.model ?? null) === row.modelId;

  const pick = (row: PickerRow) => {
    chat.changeSelection({ provider: row.provider, model: row.modelId });
    onClose();
  };

  const starClick = (e: React.MouseEvent, key: string) => {
    e.stopPropagation();
    chat.toggleFavorite(key);
  };

  const pickEffort = (value: ChatEffort) => {
    chat.changeSelection({ effort: value });
  };

  const onKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      onClose();
      return;
    }
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      setActiveIndex((prev) => Math.min(filtered.length - 1, prev + 1));
      return;
    }
    if (e.key === 'ArrowUp') {
      e.preventDefault();
      setActiveIndex((prev) => Math.max(0, prev - 1));
      return;
    }
    if (e.key === 'Enter') {
      const row = filtered[activeIndex];
      if (!row) return;
      e.preventDefault();
      pick(row);
    }
  };

  const railProviders = chat.catalog?.providers.length
    ? chat.catalog.providers.map((p) => p.provider)
    : PROVIDER_ORDER;
  const currentModelLabel = modelLabel(chat.selection.provider, chat.selection.model ?? null);

  return (
    <div className={styles.picker} onKeyDown={onKeyDown} data-chat-popover>
      <div className={styles.rail}>
        <button
          type="button"
          className={`${styles.tab} ${tab === 'favorites' ? styles.tabActive : ''}`}
          onClick={() => setTab('favorites')}
          aria-label="Favorites"
        >
          <Star size={13} strokeWidth={2} />
        </button>
        {railProviders.map((provider) => {
          const Icon = PROVIDER_ICON[provider];
          return (
            <button
              type="button"
              key={provider}
              className={`${styles.tab} ${tab === provider ? styles.tabActive : ''}`}
              onClick={() => setTab(provider)}
              aria-label={PROVIDER_LABEL[provider]}
            >
              <Icon size={13} />
            </button>
          );
        })}
      </div>
      <div className={styles.middle}>
        <div className={styles.searchRow}>
          <Search size={12} strokeWidth={2} className={styles.searchIcon} />
          <input
            className={styles.search}
            autoFocus
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            placeholder="Search models..."
          />
        </div>
        <div className={styles.rows}>
          {filtered.length === 0 && <div className={styles.empty}>No models</div>}
          {filtered.map((row, index) => {
            const Icon = PROVIDER_ICON[row.provider];
            const selected = isSelected(row);
            const favorite = chat.favorites.includes(row.key);
            return (
              <div
                key={row.key}
                className={`${styles.row} ${selected ? styles.rowSelected : ''} ${index === activeIndex ? styles.rowActive : ''}`}
                onClick={() => pick(row)}
              >
                <span className={styles.rowIcon}>
                  <Icon size={12} />
                </span>
                <span className={styles.rowLabel}>{row.label}</span>
                {selected && <Check size={12} strokeWidth={2} className={styles.rowCheck} />}
                <button
                  type="button"
                  className={`${styles.star} ${favorite ? styles.starVisible : ''}`}
                  onClick={(e) => starClick(e, row.key)}
                  aria-label="Toggle favorite"
                >
                  <Star size={12} strokeWidth={2} className={favorite ? styles.starOn : styles.starOff} />
                </button>
              </div>
            );
          })}
        </div>
      </div>
      <div className={styles.efforts}>
        <div className={styles.effortHeader}>
          <span className={styles.effortTitle}>Reasoning</span>
          <span className={styles.effortModel}>{currentModelLabel}</span>
        </div>
        {EFFORTS.map((effort) => (
          <button
            type="button"
            key={effort.value}
            className={`${styles.effortRow} ${styles[effort.tone]} ${chat.selection.effort === effort.value ? styles.effortSelected : ''}`}
            onClick={() => pickEffort(effort.value)}
          >
            {effort.label}
            {chat.selection.effort === effort.value && <Check size={12} strokeWidth={2} className={styles.rowCheck} />}
          </button>
        ))}
      </div>
    </div>
  );
};

export default ModelPicker;