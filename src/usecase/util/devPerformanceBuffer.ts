const CLEAR_INTERVAL_MS = 10_000;

// React's dev build records a performance.measure (with a prop diff) on every render, and the browser keeps
// them in native memory with no cap: a streaming chat grew the renderer by about 300 MB a minute.
export const capDevPerformanceBuffer = () => {
  if (!import.meta.env.DEV) return;
  window.setInterval(() => performance.clearMeasures(), CLEAR_INTERVAL_MS);
};
