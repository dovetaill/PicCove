import { useEffect, useState } from 'react';

type CachedPreview = {
  url?: string;
  promise: Promise<string>;
  refs: number;
};

const cache = new Map<string, CachedPreview>();
let activeDecodes = 0;
const decodeWaiters: Array<() => void> = [];

function acquireDecode(): Promise<void> {
  if (activeDecodes < 2) {
    activeDecodes += 1;
    return Promise.resolve();
  }
  return new Promise((resolve) => {
    decodeWaiters.push(() => {
      activeDecodes += 1;
      resolve();
    });
  });
}

function releaseDecode() {
  activeDecodes = Math.max(0, activeDecodes - 1);
  const next = decodeWaiters.shift();
  if (next) next();
}

async function generateDownsampledUrl(file: File): Promise<string> {
  if (
    file.type === 'image/gif' ||
    file.size <= 384 * 1024 ||
    typeof createImageBitmap !== 'function' ||
    typeof document === 'undefined'
  ) {
    return URL.createObjectURL(file);
  }
  await acquireDecode();
  try {
    const bitmap = await createImageBitmap(file);
    try {
      const maxEdge = Math.max(bitmap.width, bitmap.height);
      if (maxEdge <= 512) {
        return URL.createObjectURL(file);
      }
      const scale = 512 / maxEdge;
      const width = Math.max(1, Math.round(bitmap.width * scale));
      const height = Math.max(1, Math.round(bitmap.height * scale));
      const canvas = document.createElement('canvas');
      canvas.width = width;
      canvas.height = height;
      const ctx = canvas.getContext('2d');
      if (!ctx) {
        return URL.createObjectURL(file);
      }
      ctx.drawImage(bitmap, 0, 0, width, height);
      const blob = await new Promise<Blob | null>((resolve) =>
        canvas.toBlob(resolve, 'image/webp', 0.82),
      );
      return blob ? URL.createObjectURL(blob) : URL.createObjectURL(file);
    } finally {
      bitmap.close();
    }
  } catch {
    return URL.createObjectURL(file);
  } finally {
    releaseDecode();
  }
}

export function retainPreview(id: string, file: File): Promise<string> {
  let entry = cache.get(id);
  if (!entry) {
    const preview: CachedPreview = {
      refs: 0,
      promise: generateDownsampledUrl(file).then((url) => {
        preview.url = url;
        if (preview.refs === 0) {
          cache.delete(id);
          URL.revokeObjectURL(url);
        }
        return url;
      }).catch((error) => {
        cache.delete(id);
        throw error;
      }),
    };
    cache.set(id, preview);
    entry = preview;
  }
  entry.refs++;
  return entry.promise;
}

export function releasePreview(id: string) {
  const entry = cache.get(id);
  if (entry && --entry.refs === 0 && entry.url) {
    cache.delete(id);
    URL.revokeObjectURL(entry.url);
  }
}

export function useStagedPreview(id: string, file?: File): string | null {
  const [url, setUrl] = useState<string | null>(() => cache.get(id)?.url ?? null);

  useEffect(() => {
    if (!file) {
      setUrl(null);
      return;
    }
    let cancelled = false;
    void retainPreview(id, file).then((generated) => {
      if (!cancelled) setUrl(generated);
    });
    return () => {
      cancelled = true;
      releasePreview(id);
    };
  }, [id, file]);

  return file ? url : null;
}
