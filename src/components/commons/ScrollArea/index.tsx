import React from 'react';

import { attachOverlayScroll } from '~/usecase/util/overlayScroll';

type ScrollAreaProps = React.ComponentPropsWithRef<'div'>;

const ScrollArea = ({ ref, ...rest }: ScrollAreaProps) => {
  const elRef = React.useRef<HTMLDivElement | null>(null);

  React.useImperativeHandle(ref, () => elRef.current as HTMLDivElement, []);

  React.useLayoutEffect(() => {
    const el = elRef.current;
    if (el) return attachOverlayScroll(el);
  }, []);

  return <div {...rest} ref={elRef} data-overlayscrollbars-initialize="" />;
};

export default ScrollArea;
