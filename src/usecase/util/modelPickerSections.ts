import type { PromptBarModelPicker, PromptBarPickerModel } from '~/domain/interfaces/promptBar.interface';

export interface PickerRow {
  key: string;
  label: string;
  provider: string;
  modelId: string | null;
}

export interface PickerSection {
  id: 'favorites' | 'provider' | 'older' | 'results';
  label: string | null;
  rows: PickerRow[];
}

type PickerCatalog = Pick<PromptBarModelPicker, 'providers' | 'favorites'>;

const toRow = (provider: string, model: PromptBarPickerModel): PickerRow => ({
  key: `${provider}:${model.id ?? ''}`,
  label: model.label,
  provider,
  modelId: model.id
});

const favoriteRow = ({ providers }: PickerCatalog, key: string): PickerRow | null => {
  const split = key.indexOf(':');
  const modelId = key.slice(split + 1);
  if (split <= 0 || modelId === '') return null;
  const provider = key.slice(0, split);
  const model = providers.find((p) => p.provider === provider)?.models.find((m) => m.id === modelId);
  return { key, provider, modelId, label: model?.label ?? modelId };
};

export const searchPickerRows = ({ providers }: PickerCatalog, query: string): PickerSection[] => {
  const term = query.trim().toLowerCase();
  const rows = providers.flatMap((p) =>
    p.models.filter((m) => `${p.label} ${m.label}`.toLowerCase().includes(term)).map((m) => toRow(p.provider, m))
  );
  return rows.length > 0 ? [{ id: 'results', label: null, rows }] : [];
};

export const browsePickerRows = (catalog: PickerCatalog, tab: string): PickerSection[] => {
  const favorites = catalog.favorites.map((key) => favoriteRow(catalog, key)).filter((row): row is PickerRow => row !== null);
  const pinned = new Set(favorites.map((row) => row.key));
  const provider = catalog.providers.find((p) => p.provider === tab);
  const rowsOf = (older: boolean) =>
    (provider?.models ?? [])
      .filter((m) => Boolean(m.older) === older)
      .map((m) => toRow(tab, m))
      .filter((row) => !pinned.has(row.key));

  const sections: PickerSection[] = [
    { id: 'favorites', label: 'Favorites', rows: favorites },
    { id: 'provider', label: favorites.length > 0 ? (provider?.label ?? null) : null, rows: rowsOf(false) },
    { id: 'older', label: 'Older', rows: rowsOf(true) }
  ];
  return sections.filter((section) => section.rows.length > 0);
};
