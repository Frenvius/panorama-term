export type ImageMarkerSegment = { kind: 'text'; text: string } | { kind: 'image'; label: string; path: string };

const IMAGE_MARKER_RE = /\[(Image #(\d+))\]/g;

export const removeImageMarkers = (text: string): string => text.replace(IMAGE_MARKER_RE, '');

export const stripImageMarkers = (text: string): string => removeImageMarkers(text).trim();

export const splitImageMarkers = (text: string, images: string[]): ImageMarkerSegment[] => {
  const segments: ImageMarkerSegment[] = [];
  let last = 0;
  for (const match of text.matchAll(IMAGE_MARKER_RE)) {
    const path = images[Number(match[2]) - 1];
    if (path === undefined) continue;
    if (match.index > last) segments.push({ kind: 'text', text: text.slice(last, match.index) });
    segments.push({ kind: 'image', label: match[1], path });
    last = match.index + match[0].length;
  }
  if (last < text.length) segments.push({ kind: 'text', text: text.slice(last) });
  return segments;
};
