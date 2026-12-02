import type { Picture } from './api';
import { MiB } from './api';

export const SMALL_UPLOAD_BYTES = 10 * MiB;

// Leave time for server processing after a transfer at 128 KiB/s.
export function uploadTimeout(bytes: number) {
  return bytes <= SMALL_UPLOAD_BYTES ? undefined : 120_000 + Math.ceil(bytes / MiB) * 8000;
}

export async function uploadHash(file: Blob, signal?: AbortSignal): Promise<string> {
  if (file.size <= SMALL_UPLOAD_BYTES && globalThis.crypto?.subtle) {
    const digest = await crypto.subtle.digest('SHA-256', await file.arrayBuffer());
    return Array.from(new Uint8Array(digest), b => b.toString(16).padStart(2, '0')).join('');
  }
  const { sha256 } = await import('@noble/hashes/sha2.js');
  const hash = sha256.create();
  for (let offset = 0; offset < file.size; offset += MiB) {
    signal?.throwIfAborted();
    hash.update(new Uint8Array(await file.slice(offset, offset + MiB).arrayBuffer()));
  }
  return Array.from(hash.digest(), b => b.toString(16).padStart(2, '0')).join('');
}

export class UploadError extends Error {
  constructor(
    message: string,
    public status: number,
  ) {
    super(message);
  }
}

export function uploadImage(
  path: string,
  body: FormData,
  onProgress: (percent: number) => void,
  signal?: AbortSignal,
  timeoutMs = 120_000,
): Promise<Picture & { duplicate?: boolean }> {
  return new Promise((resolve, reject) => {
    const request = new XMLHttpRequest();
    request.open('POST', `/api/v1${path}`);
    const abort = () => request.abort();
    request.onloadend = () => signal?.removeEventListener('abort', abort);
    request.timeout = timeoutMs;
    request.ontimeout = () => reject(new UploadError('上传超时，请重试', 0));
    if (signal) {
      if (signal.aborted) return reject(new UploadError('上传已中止', 0));
      signal.addEventListener('abort', abort, { once: true });
    }
    request.responseType = 'json';
    request.upload.onprogress = (event) => {
      if (event.lengthComputable)
        onProgress(
          Math.min(99, Math.round((event.loaded / event.total) * 100)),
        );
    };
    request.upload.onload = () => onProgress(100);
    request.onload = () => {
      if (request.status >= 200 && request.status < 300) {
        if (typeof request.response?.id !== 'string' || !request.response.id)
          reject(new UploadError('上传响应不完整，结果待核对，请重试', 0));
        else resolve(request.response);
      } else
        reject(
          new UploadError(
            request.response?.error || `上传失败 (${request.status})`,
            request.status,
          ),
        );
    };
    request.onerror = () => reject(new UploadError('网络连接失败，请重试', 0));
    request.onabort = () => reject(new UploadError('上传已中止', 0));
    request.send(body);
  });
}
