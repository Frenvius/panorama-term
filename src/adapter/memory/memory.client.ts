import type { MemoryUsage } from '~/domain/interfaces/memory.interface';

import { invoke } from '~/adapter/transport';

export const fetchMemoryUsage = (): Promise<MemoryUsage> => invoke('memory_usage');
