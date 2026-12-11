import type { PromptBarModelPicker } from '~/domain/interfaces/promptBar.interface';

import React from 'react';
import { Check, Search, Star, Zap } from 'lucide-react';

import ClaudeLogo from '~/components/commons/ClaudeLogo';
import { AntigravityLogo, CodexLogo, GenericAgentLogo, KimiLogo, OpenCodeLogo, PiLogo } from '~/components/commons/AgentIcons';

import styles from './styles.module.scss';

interface ModelPickerProps {
  picker: PromptBarModelPicker;
  onClose: () => void;
}

type PickerTab = 'favorites' | string;

interface PickerRow {
  key: string;
  provider: string;
  modelId: string | null;
  label: string;
}

const PROVIDER_ICON: Record<string, typeof ClaudeLogo> = {
  claude: ClaudeLogo,
  codex: CodexLogo,
  antigravity: AntigravityLogo,
  pi: PiLogo,
  kimi: KimiLogo,
  opencode: OpenCodeLogo
};

const iconFor = (provider: string) => PROVIDER_ICON[provider] ?? GenericAgentLogo;

const parseFavoriteKey = (key: string): { provider: string; modelId: string | null } | null => {
  const index = key.indexOf(':');
  if (index <= 0) return null;
  const provider = key.slice(0, index);
  const modelId = key.slice(index + 1);
  return { provider, modelId: modelId === '' ? null : modelId };
};

const ModelPicker = ({ picker, onClose }: ModelPickerProps) => {
  const [tab, setTab] = React.useState<PickerTab>(picker.selectedProvider);
  const [search, setSearch] = React.useState('');
  const [activeIndex, setActiveIndex] = React.useState(0);

  const modelLabel = (provider: string, modelId: string | null): string => {
    if (modelId === null) return 'Default';
    return picker.providers
      .find((p) => p.provider === provider)
      ?.models.find((m) => m.id === modelId)?.label ?? modelId;
  };

  const rows = React.useMemo<PickerRow[]>(() => {
    if (tab === 'favorites') {
      return picker.favorites
        .map((key) => {
          const parsed = parseFavoriteKey(key);
          if (!parsed) return null;
          return { key, provider: parsed.provider, modelId: parsed.modelId, label: modelLabel(parsed.provider, parsed.modelId) };
        })
        .filter((row): row is PickerRow => row !== null);
    }
    const provider = picker.providers.find((p) => p.provider === tab);
    const defaultRow: PickerRow = { key: `${tab}:`, provider: tab, modelId: null, label: 'Default' };
    const modelRows = (provider?.models ?? []).map((model) => ({
      key: `${tab}:${model.id ?? ''}`,
      provider: tab,
      modelId: model.id,
      label: model.label
    }));
    return [defaultRow, ...modelRows];
  }, [tab, picker]);

  const filtered = React.useMemo(() => {
    const query = search.toLowerCase();
    return query ? rows.filter((row) => row.label.toLowerCase().includes(query)) : rows;
  }, [rows, search]);

  React.useEffect(() => {
    setActiveIndex(0);
  }, [tab, search]);

  const isSelected = (row: PickerRow): boolean =>
    picker.selectedProvider === row.provider && (picker.selectedModel ?? null) === row.modelId;

  const pick = (row: PickerRow) => {
    picker.pickModel(row.provider, row.modelId);
    onClose();
  };

  const starClick = (e: React.MouseEvent, key: string) => {
    e.stopPropagation();
    picker.toggleFavorite(key);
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

  const currentModelLabel = modelLabel(picker.selectedProvider, picker.selectedModel ?? null);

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
        {picker.providers.map((provider) => {
          const Icon = iconFor(provider.provider);
          return (
            <button
              type="button"
              key={provider.provider}
              className={`${styles.tab} ${tab === provider.provider ? styles.tabActive : ''}`}
              onClick={() => setTab(provider.provider)}
              aria-label={provider.label}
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
            const Icon = iconFor(row.provider);
            const selected = isSelected(row);
            const favorite = picker.favorites.includes(row.key);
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
        {picker.efforts.map((effort) => (
          <button
            type="button"
            key={effort.id}
            className={`${styles.effortRow} ${effort.tone ? styles[effort.tone] : ''} ${picker.selectedEffort === effort.id ? styles.effortSelected : ''}`}
            onClick={() => picker.pickEffort(effort.id)}
          >
            {effort.label}
            {picker.selectedEffort === effort.id && <Check size={12} strokeWidth={2} className={styles.rowCheck} />}
          </button>
        ))}
        {picker.fastAvailable && picker.onToggleFast && (
          <button
            type="button"
            className={`${styles.effortRow} ${picker.fast ? styles.effortSelected : ''}`}
            onClick={picker.onToggleFast}
            aria-pressed={picker.fast === true}
          >
            <span className={styles.effortFast}>
              <Zap size={12} />
              Fast mode
            </span>
            {picker.fast && <Check size={12} strokeWidth={2} className={styles.rowCheck} />}
          </button>
        )}
      </div>
    </div>
  );
};

export default ModelPicker;