import { invoke } from '@tauri-apps/api/core';
import { emit } from '@tauri-apps/api/event';
import { remoteStatus } from '~/adapter/remote/remote.client';
import { invoke as hostInvoke, isRemote } from '~/adapter/transport';

export const writeClipboard = async (text: string): Promise<boolean> => {
  if (!navigator.clipboard?.writeText) return false;
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
};

const imageToPng = async (src: string): Promise<Blob> => {
  const image = new Image();
  image.crossOrigin = 'anonymous';
  image.src = src;
  await image.decode();
  const canvas = document.createElement('canvas');
  canvas.width = image.naturalWidth;
  canvas.height = image.naturalHeight;
  canvas.getContext('2d')?.drawImage(image, 0, 0);
  return new Promise((resolve, reject) => {
    canvas.toBlob((blob) => (blob ? resolve(blob) : reject(new Error('image could not be encoded'))), 'image/png');
  });
};

export const writeClipboardImage = async (src: string): Promise<boolean> => {
  try {
    await navigator.clipboard.write([new ClipboardItem({ 'image/png': imageToPng(src) })]);
    return true;
  } catch {
    return false;
  }
};

export const readClipboard = (): Promise<string> => {
  if (!navigator.clipboard?.readText) return Promise.resolve('');
  return navigator.clipboard.readText().catch(() => '');
};

export const hasClipboardImage = async (): Promise<boolean> => {
  if (navigator.clipboard?.read) {
    try {
      const items = await navigator.clipboard.read();
      if (items.some((item) => item.types.some((t) => t.startsWith('image/')))) return true;
    } catch {
      void 0;
    }
  }
  return invoke<boolean>('has_clipboard_image').catch(() => false);
};

const MIME_EXT: Record<string, string> = {
  'image/png': 'png',
  'image/jpeg': 'jpg',
  'image/gif': 'gif',
  'image/webp': 'webp',
  'image/bmp': 'bmp',
  'image/avif': 'avif'
};

// The WebKitGTK bundled in the AppImage (2.50) fires the paste event with an empty clipboardData
// when the clipboard holds an image; only the async API sees it there.
export const readClipboardImages = async (): Promise<Blob[]> => {
  if (!navigator.clipboard?.read) return [];
  try {
    const out: Blob[] = [];
    for (const item of await navigator.clipboard.read()) {
      const type = item.types.find((t) => t in MIME_EXT);
      if (type) out.push(await item.getType(type));
    }
    return out;
  } catch {
    return [];
  }
};

export const writeTempImage = async (blob: Blob, token: string): Promise<string> => {
  if (blob.size > 5 * 1024 * 1024) throw new Error('image too large (>5MB)');
  const ext = MIME_EXT[blob.type];
  if (!ext) throw new Error(`unsupported image type: ${blob.type}`);
  const buf = await blob.arrayBuffer();
  const name = `paste_${token}.${ext}`;
  if (!isRemote()) return invoke<string>('write_temp_image', buf, { headers: { 'x-image-name': name } });
  const bytes = new Uint8Array(buf);
  let path = '';
  const relay = (await remoteStatus().catch(() => null))?.transport === 'relay';
  const started = Date.now();
  let last = 0;
  let shown = false;
  try {
    for (let offset = 0; offset < bytes.length || offset === 0; offset += 32768) {
      path = await hostInvoke<string>('upload_image_chunk', {
        name,
        bytes: Array.from(bytes.subarray(offset, offset + 32768)),
        first: offset === 0,
        last: offset + 32768 >= bytes.length
      });
      const now = Date.now();
      if (relay && now - started >= 2000 && now - last >= 250) {
        await emit('remote-transfer', { direction: 'up', done: Math.min(offset + 32768, bytes.length), total: bytes.length }).catch(() => {});
        shown = true;
        last = now;
      }
    }
  } finally {
    if (shown) await emit('remote-transfer', { done: true }).catch(() => {});
  }
  return path;
};

export const readTempImage = async (path: string): Promise<string> => {
  const buf = await hostInvoke<ArrayBuffer>('read_temp_image', { path });
  return URL.createObjectURL(new Blob([buf]));
};
