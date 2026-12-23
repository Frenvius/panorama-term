import React from 'react';

import ImageRef from '../ImageRef';
import { highlightText } from '../highlight';
import { splitImageMarkers } from '~/usecase/util/imageMarkers';

interface UserTextProps {
  text: string;
  query?: string;
  active?: boolean;
  images: string[];
}

const UserText = ({ text, query, active, images }: UserTextProps) => {
  const segments = React.useMemo(() => splitImageMarkers(text, images), [text, images]);

  return segments.map((segment, index) =>
    segment.kind === 'image' ? (
      <ImageRef key={index} path={segment.path} label={segment.label} />
    ) : (
      <React.Fragment key={index}>{highlightText(segment.text, query, active)}</React.Fragment>
    )
  );
};

export default UserText;
