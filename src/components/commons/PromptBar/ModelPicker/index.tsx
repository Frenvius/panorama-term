import type { PickerRow } from '~/usecase/util/modelPickerSections';
import type { PromptBarModelPicker } from '~/domain/interfaces/promptBar.interface';

import React from 'react';
import { RefreshCw, Search, Zap } from 'lucide-react';

import AgentLogo from '~/components/commons/AgentLogo';
import ScrollArea from '~/components/commons/ScrollArea';
import Switch from '~/components/commons/Settings/Switch';
import { browsePickerRows, searchPickerRows } from '~/usecase/util/modelPickerSections';

import ModelRow from './ModelRow';
import styles from './styles.module.scss';

interface ModelPickerProps {
  picker: PromptBarModelPicker;
  onClose: () => void;
}

const EDGE_GAP = 8;
const TAB_SLIDE = 12;

const keepSearchFocus = (e: React.MouseEvent) => e.preventDefault();

const ModelPicker = ({ picker, onClose }: ModelPickerProps) => {
  const [tab, setTab] = React.useState(picker.selectedProvider);
  const [slideFrom, setSlideFrom] = React.useState(0);
  const [search, setSearch] = React.useState('');
  const [cursor, setCursor] = React.useState<number | null>(null);
  const [refreshing, setRefreshing] = React.useState(false);
  const [refreshError, setRefreshError] = React.useState<string | null>(null);
  const [maxHeight, setMaxHeight] = React.useState<number>();
  const pickerRef = React.useRef<HTMLDivElement>(null);
  const listRef = React.useRef<HTMLDivElement>(null);
  const revealTabRef = React.useRef(false);

  const { providers, favorites } = picker;
  const searching = search.trim() !== '';
  const sections = React.useMemo(
    () => (searching ? searchPickerRows({ providers, favorites }, search) : browsePickerRows({ providers, favorites }, tab)),
    [providers, favorites, searching, search, tab]
  );
  const rows = sections.flatMap((section) => section.rows);

  const isSelected = (row: PickerRow): boolean =>
    picker.selectedProvider === row.provider && (picker.selectedModel ?? null) === row.modelId;

  const activeIndex = cursor ?? (searching ? 0 : rows.findIndex(isSelected));
  const activeKey = rows[activeIndex]?.key;

  React.useLayoutEffect(() => {
    const el = pickerRef.current;
    if (!el) return;
    const { bottom } = el.getBoundingClientRect();
    const tile = el.closest<HTMLElement>('[data-chat-tile]');
    const box = tile?.getBoundingClientRect();
    const canvasZoom = tile && box ? box.height / tile.offsetHeight : 1;
    setMaxHeight((bottom - (box?.top ?? 0)) / canvasZoom - EDGE_GAP);
  }, []);

  React.useLayoutEffect(() => {
    const list = listRef.current;
    const row = activeKey ? list?.querySelector<HTMLElement>(`[data-row-key="${CSS.escape(activeKey)}"]`) : null;
    if (!list || !row) return;
    if (row.offsetTop < list.scrollTop) list.scrollTop = row.offsetTop;
    else if (row.offsetTop + row.offsetHeight > list.scrollTop + list.clientHeight) {
      list.scrollTop = row.offsetTop + row.offsetHeight - list.clientHeight;
    }
  }, [activeKey, maxHeight]);

  React.useLayoutEffect(() => {
    const list = listRef.current;
    if (!list || !revealTabRef.current) return;
    revealTabRef.current = false;
    const models = list.querySelector<HTMLElement>('[data-section="provider"], [data-section="older"]');
    list.scrollTop = models && models.offsetTop > list.clientHeight / 2 ? models.offsetTop : 0;
  }, [tab]);

  const selectTab = (provider: string) => {
    const indexOf = (id: string) => providers.findIndex((p) => p.provider === id);
    revealTabRef.current = provider !== tab;
    setSlideFrom(Math.sign(indexOf(provider) - indexOf(tab)) * TAB_SLIDE);
    setTab(provider);
    setSearch('');
    setCursor(null);
  };

  const changeSearch = (e: React.ChangeEvent<HTMLInputElement>) => {
    setSearch(e.target.value);
    setCursor(null);
  };

  const pick = (row: PickerRow) => {
    picker.pickModel(row.provider, row.modelId);
    onClose();
  };

  const refresh = () => {
    if (refreshing) return;
    setRefreshing(true);
    setRefreshError(null);
    picker
      .refreshModels()
      .catch((err: unknown) => setRefreshError(err instanceof Error ? err.message : String(err)))
      .finally(() => setRefreshing(false));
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
      setCursor(Math.min(rows.length - 1, activeIndex + 1));
      return;
    }
    if (e.key === 'ArrowUp') {
      e.preventDefault();
      setCursor(Math.max(0, activeIndex - 1));
      return;
    }
    if (e.key === 'Enter' && e.target instanceof HTMLInputElement) {
      const row = rows[activeIndex];
      if (!row) return;
      e.preventDefault();
      pick(row);
    }
  };

  return (
    <div ref={pickerRef} className={styles.picker} style={{ maxHeight }} onKeyDown={onKeyDown} data-chat-popover>
      <div className={styles.tabs}>
        {providers.map(({ provider, label }) => (
          <button
            type="button"
            key={provider}
            className={styles.tab}
            aria-label={label}
            aria-pressed={provider === tab}
            data-tooltip={provider === tab ? undefined : label}
            onClick={() => selectTab(provider)}
            onMouseDown={keepSearchFocus}
          >
            <AgentLogo agent={provider} size={14} />
            <span className={styles.tabLabel}>
              <span>{label}</span>
            </span>
          </button>
        ))}
      </div>
      <ScrollArea ref={listRef} className={styles.list} style={{ '--slide-from': `${slideFrom}px` } as React.CSSProperties}>
        {rows.length === 0 && <div className={styles.empty}>{searching ? `No model matches "${search.trim()}"` : 'No models'}</div>}
        {sections.map((section) => (
          <div
            key={section.id === 'provider' || section.id === 'older' ? `${section.id}:${tab}` : section.id}
            className={styles.section}
            data-section={section.id}
          >
            {section.label && <div className={styles.heading}>{section.label}</div>}
            {section.rows.map((row) => (
              <ModelRow
                key={row.key}
                row={row}
                active={row.key === activeKey}
                selected={isSelected(row)}
                favorite={favorites.includes(row.key)}
                showLogo={section.id === 'favorites' || section.id === 'results'}
                onPick={pick}
                onToggleFavorite={picker.toggleFavorite}
              />
            ))}
          </div>
        ))}
      </ScrollArea>
      {refreshError && (
        <div className={styles.refreshError} role="alert">
          Refresh failed: {refreshError}
        </div>
      )}
      <div className={styles.field}>
        <Search size={13} strokeWidth={2} className={styles.fieldIcon} />
        <input
          autoFocus
          value={search}
          onChange={changeSearch}
          className={styles.search}
          aria-label="Search all models"
          placeholder="Search all models"
        />
        <button
          type="button"
          onClick={refresh}
          aria-busy={refreshing}
          className={styles.refresh}
          onMouseDown={keepSearchFocus}
          aria-label="Refresh models"
          data-tooltip={refreshing ? 'Refreshing models...' : 'Refresh models'}
        >
          <RefreshCw size={13} strokeWidth={2} className={refreshing ? styles.spin : undefined} />
        </button>
      </div>
      {picker.fastAvailable && picker.onToggleFast && (
        <label className={styles.fast}>
          <Zap size={13} strokeWidth={2} />
          <span className={styles.fastLabel}>Fast mode</span>
          <Switch checked={picker.fast === true} onChange={picker.onToggleFast} label="Fast mode" />
        </label>
      )}
    </div>
  );
};

export default ModelPicker;
