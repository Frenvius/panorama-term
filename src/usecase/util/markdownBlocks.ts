const FENCE_LINE = /^ {0,3}(`{3,}|~{3,})/;
const BLANK_LINE = /^[ \t]*$/;
const DEFINITION_LINE = /^ {0,3}\[[^\]]+\]:/;

export const splitMarkdownBlocks = (text: string): string[] => {
  const lines = text.split('\n');
  const blocks: string[] = [];
  let current: string[] = [];
  let fence: { marker: string; length: number } | null = null;
  let documentWide = false;

  for (const line of lines) {
    const marker = FENCE_LINE.exec(line);
    if (fence !== null) {
      if (marker !== null && marker[1][0] === fence.marker && marker[1].length >= fence.length) fence = null;
    } else if (marker !== null) {
      fence = { marker: marker[1][0], length: marker[1].length };
    }
    if (fence === null && BLANK_LINE.test(line)) {
      if (current.length > 0) {
        blocks.push(current.join('\n'));
        current = [];
      }
      continue;
    }
    if (fence === null && DEFINITION_LINE.test(line)) documentWide = true;
    current.push(line);
  }
  if (current.length > 0) blocks.push(current.join('\n'));
  if (documentWide) return [text];
  return blocks.length > 0 ? blocks : [text];
};