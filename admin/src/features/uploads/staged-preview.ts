import { useEffect, useState } from 'react';

type CachedPreview = {
  url: string;
  refs: number;
};

const cache = new Map<string, CachedPreview>();
const pending = new Map<string, Promise<string>>();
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
  const hit = cache.get(id);
  if (hit) {
    hit.refs += 1;
    return Promise.resolve(hit.url);
  }
  let inflight = pending.get(id);
  if (!inflight) {
    inflight = generateDownsampledUrl(file).then((url) => {
      pending.delete(id);
      const existing = cache.get(id);
      if (existing) {
        URL.revokeObjectURL(url);
        existing.refs += 1;
        return existing.url;
      }
      cache.set(id, { url, refs: 1 });
      return url;
    });
    pending.set(id, inflight);
  } else {
    inflight = inflight.then((url) => {
      const existing = cache.get(id);
      if (existing) {
        existing.refs += 1;
        return existing.url;
      }
      cache.set(id, { url, refs: 1 });
      return url;
    });
  }
  return inflight;
}

export function releasePreview(id: string) {
  const hit = cache.get(id);
  if (!hit) return;
  hit.refs -= 1;
  if (hit.refs <= 0) {
    cache.delete(id);
    URL.revokeObjectURL(hit.url);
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
    let retained = false;
    void retainPreview(id, file).then((generated) => {
      if (cancelled) {
        releasePreview(id);
        return;
      }
      retained = true;
      setUrl(generated);
    });
    return () => {
      cancelled = true;
      if (retained) {
        releasePreview(id);
      }
    };
  }, [id, file]);

  return file ? url : null;
}
