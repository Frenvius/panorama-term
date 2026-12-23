export const CLOSE_DELAY = 120;

export const PROVIDER_NAMES = { codex: 'Codex', claude: 'Claude', antigravity: 'Antigravity' };

export const ERROR_TEXT: Record<string, string> = {
  'no-data': 'No data yet',
  'signed-out': 'Sign in to see usage',
  unsupported: 'Update the CLI to see usage',
  'rate-limited': 'Rate limited, retrying in a few minutes'
};

export const WINDOW_TITLES: Record<string, string> = { weekly: 'Weekly', session: 'Session', fable: 'Fable weekly' };

export const usageLevel = (used: number): 'mid' | 'high' | null => {
  if (used >= 80) return 'high';
  return used >= 60 ? 'mid' : null;
};

export const formatLeft = (ms: number) => {
  const minutes = Math.max(0, Math.round(ms / 60000));
  const days = Math.floor(minutes / 1440);
  const hours = Math.floor((minutes % 1440) / 60);
  if (days > 0) return `${days}d${hours}h`;
  return hours > 0 ? `${hours}h${minutes % 60}m` : `${minutes}m`;
};

export const formatRelativeTime = (ms: number): string => {
  const diff = Date.now() - ms;
  const minutes = Math.floor(diff / 60000);
  const hours = Math.floor(minutes / 60);
  const days = Math.floor(hours / 24);
  if (days > 0) return `${days}d ago`;
  if (hours > 0) return `${hours}h ago`;
  if (minutes > 0) return `${minutes}m ago`;
  return 'just now';
};

export const formatReset = (resetsAt: number) => {
  const date = new Date(resetsAt);
  const sameDay = date.toDateString() === new Date().toDateString();
  const when = sameDay
    ? date.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' })
    : date.toLocaleString(undefined, { hour: '2-digit', weekday: 'short', minute: '2-digit' });
  return `Resets in ${formatLeft(resetsAt - Date.now())} · ${when}`;
};
