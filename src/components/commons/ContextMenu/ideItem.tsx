import type { IdeInfo } from '~/adapter/shell/shell.client';
import type { ContextMenuEntry } from '~/components/commons/ContextMenu';

import { Code2, Loader2 } from 'lucide-react';

import { isRemote } from '~/adapter/transport';
import { openInIde } from '~/adapter/shell/shell.client';

interface IdeMenuItemOptions {
  ides: IdeInfo[];
  loading: boolean;
  spinClass: string;
  cwd: string | undefined;
}

export const ideMenuItem = ({ cwd, ides, loading, spinClass }: IdeMenuItemOptions): ContextMenuEntry => {
  if (!cwd) return { label: 'Open in IDE', icon: <Code2 size={15} strokeWidth={1.75} />, disabled: true };
  if (loading && !ides.length) {
    return { label: 'Detecting IDEs...', icon: <Loader2 size={15} strokeWidth={1.75} className={spinClass} />, disabled: true };
  }
  if (!ides.length) return { label: 'No IDEs found', icon: <Code2 size={15} strokeWidth={1.75} />, disabled: true };
  return {
    label: 'Open in IDE',
    disabled: isRemote(),
    icon: <Code2 size={15} strokeWidth={1.75} />,
    submenu: ides.map((ide) => ({
      label: ide.recommended ? `${ide.label}  (recommended)` : ide.label,
      onSelect: () => openInIde(cwd, ide.command, ide.family)
    }))
  };
};
