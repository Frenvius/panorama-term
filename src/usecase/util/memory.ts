import type { MemoryUsage } from '~/domain/interfaces/memory.interface';

const MB = 1024 ** 2;
const GB = 1024 ** 3;

export const formatGb = (bytes: number): string => {
  const rounded = (bytes / GB).toFixed(1);
  return Number(rounded) >= 10 ? String(Math.round(bytes / GB)) : rounded;
};

export const formatMemory = (bytes: number): string => {
  const mb = Math.round(bytes / MB);
  return mb < 1024 ? `${mb} MB` : `${formatGb(bytes)} GB`;
};

export const panoramaMemory = ({ app, services, terminals }: MemoryUsage): number => app + services + terminals;

export const memoryPercent = (bytes: number, total: number): number => (total > 0 ? Math.min(100, (bytes / total) * 100) : 0);
