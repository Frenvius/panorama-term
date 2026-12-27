import type { ContextMenuEntry } from '~/components/commons/ContextMenu';

import { Copy, Undo2, Image, Link2, FolderOpen, ExternalLink, ClipboardCopy } from 'lucide-react';

import { isRemote } from '~/adapter/transport';
import { showToast } from '~/usecase/util/toasts';
import { showFile } from '~/usecase/util/showFile';
import { openUrl, revealPath } from '~/adapter/shell/shell.client';
import { writeClipboard, writeClipboardImage } from '~/adapter/clipboard/clipboard.client';

interface RowMenuOptions {
  row: Element;
  target: Element;
  onCopy: () => void;
  onRewind?: () => void;
}

const ICON = { size: 15, strokeWidth: 1.75 };

const copyImage = async (src: string) => {
  if (await writeClipboardImage(src)) showToast({ kind: 'success', message: 'Image copied' });
  else showToast({ kind: 'error', message: 'Could not copy the image' });
};

const selectionWithin = (row: Element): string => {
  const selection = window.getSelection();
  if (!selection || selection.isCollapsed || !selection.containsNode(row, true)) return '';
  return selection.toString();
};

export const rowMenuItems = ({ row, target, onCopy, onRewind }: RowMenuOptions): ContextMenuEntry[] => {
  const image = target.closest('img');
  const path = target.closest('[data-local-path]')?.getAttribute('data-local-path');
  const href = target.closest('a')?.getAttribute('href');
  const selected = selectionWithin(row);
  const items: ContextMenuEntry[] = [];

  if (image) items.push({ label: 'Copy image', icon: <Image {...ICON} />, onSelect: () => copyImage(image.src) });
  if (path) {
    items.push(
      { label: 'Reveal in explorer', icon: <FolderOpen {...ICON} />, disabled: isRemote(), onSelect: () => showFile(path) },
      { label: 'Open in default app', icon: <ExternalLink {...ICON} />, disabled: isRemote(), onSelect: () => revealPath(path) },
      { label: 'Copy path', icon: <ClipboardCopy {...ICON} />, onSelect: () => writeClipboard(path) }
    );
  }
  if (href && href !== '#') {
    items.push(
      { label: 'Open link', icon: <ExternalLink {...ICON} />, onSelect: () => openUrl(href) },
      { label: 'Copy link', icon: <Link2 {...ICON} />, onSelect: () => writeClipboard(href) }
    );
  }
  if (items.length > 0) items.push('separator');

  if (selected) items.push({ label: 'Copy selection', icon: <ClipboardCopy {...ICON} />, onSelect: () => writeClipboard(selected) });
  items.push({ label: 'Copy message', icon: <Copy {...ICON} />, onSelect: onCopy });
  if (onRewind) items.push({ label: 'Rewind to this message', icon: <Undo2 {...ICON} />, onSelect: onRewind });
  return items;
};
