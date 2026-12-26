import React from 'react';

interface ImageSize {
  width: number;
  height: number;
}

const sizes = new Map<string, ImageSize>();

// A remounted image has no size until it loads again; reserving the last rendered one keeps the rows around it still.
export const useReservedImageSize = (key: string, src: string | null) => {
  const imageRef = React.useRef<HTMLImageElement | null>(null);
  const [loadedSrc, setLoadedSrc] = React.useState<string | null>(null);
  const loaded = src !== null && loadedSrc === src;

  React.useLayoutEffect(() => {
    const image = imageRef.current;
    if (!loaded || !image || image.offsetHeight === 0) return;
    sizes.set(key, { width: image.offsetWidth, height: image.offsetHeight });
  }, [key, loaded]);

  const markLoaded = () => setLoadedSrc(src);

  return { imageRef, markLoaded, reserved: loaded ? undefined : sizes.get(key) };
};
