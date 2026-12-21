import type { Tile } from '~/domain/interfaces/canvas.interface';

export const isHeadlessTile = (t: Tile): boolean => Boolean(t.orchWorker);
