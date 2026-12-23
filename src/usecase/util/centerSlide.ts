import type { SidebarSlide } from '~/usecase/util/chatShift';

export interface CenterSlide {
  animation: Animation;
  read: () => SidebarSlide;
}

type SlideListener = () => void;

const listeners = new Set<SlideListener>();
let current: CenterSlide | null = null;

export const startCenterSlide = (slide: CenterSlide): void => {
  current = slide;
  listeners.forEach((listener) => listener());
};

export const isCenterSliding = (): boolean => current?.animation.playState === 'running';

export const readCenterSlide = (): SidebarSlide | null =>
  current && current.animation.playState !== 'idle' ? current.read() : null;

export const onCenterSlide = (listener: SlideListener): (() => void) => {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
};
