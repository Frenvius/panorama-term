import { showToast } from '~/usecase/util/toasts';
import { showInFolder } from '~/adapter/shell/shell.client';

export const showFile = (path: string): void => {
  showInFolder(path).catch((err) => showToast({ kind: 'error', message: 'Could not show the file', detail: String(err) }));
};
