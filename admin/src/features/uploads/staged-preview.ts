import { useEffect, useState } from 'react';
import { isVideoFile, MiB } from '@/lib/api';

type CachedPreview = {
  url?: string | null;
  promise: Promise<string | null>;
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

const posters = new WeakMap<File, Promise<Blob | null>>();

export function videoPoster(file: File): Promise<Blob | null> {
  const cached = posters.get(file);
  if (cached) return cached;
  const capture = new Promise<Blob | null>((resolve) => {
    let video: HTMLVideoElement | undefined;
    let url: string | undefined;
    let acquired = false;
    let finished = false;
    function finish(blob: Blob | null) {
      if (finished) return;
      finished = true;
      clearTimeout(timer);
      if (video) {
        video.onloadeddata = video.onerror = null;
        video.removeAttribute('src');
        video.load();
      }
      if (url) URL.revokeObjectURL(url);
      if (acquired) releaseDecode();
      resolve(blob && blob.size <= 2 * MiB ? blob : null);
    }
    // Include time spent waiting behind other previews in the upload deadline.
    const timer = setTimeout(() => finish(null), 4000);
    void acquireDecode().then(() => {
      if (finished) return releaseDecode();
      acquired = true;
      const player = document.createElement('video');
      video = player;
      url = URL.createObjectURL(file);
      player.muted = true;
      player.playsInline = true;
      player.preload = 'auto';
      player.onerror = () => finish(null);
      player.onloadeddata = () => {
        try {
          const scale = Math.min(1, 1600 / Math.max(player.videoWidth, player.videoHeight));
          const canvas = document.createElement('canvas');
          canvas.width = Math.max(1, Math.round(player.videoWidth * scale));
          canvas.height = Math.max(1, Math.round(player.videoHeight * scale));
          const ctx = canvas.getContext('2d');
          if (!ctx) return finish(null);
          ctx.drawImage(player, 0, 0, canvas.width, canvas.height);
          canvas.toBlob(finish, 'image/jpeg', 0.86);
        } catch {
          finish(null); // The upload endpoint generates a poster when browser capture fails.
        }
      };
      player.src = url;
    }).catch(() => finish(null));
  });
  posters.set(file, capture);
  return capture;
}

async function generateDownsampledUrl(file: File): Promise<string | null> {
  if (isVideoFile(file)) {
    const poster = await videoPoster(file);
    return poster ? URL.createObjectURL(poster) : null;
  }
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

export function retainPreview(id: string, file: File): Promise<string | null> {
  let entry = cache.get(id);
  if (!entry) {
    const preview: CachedPreview = {
      refs: 0,
      promise: generateDownsampledUrl(file).then((url) => {
        preview.url = url;
        if (preview.refs === 0) {
          cache.delete(id);
          if (url) URL.revokeObjectURL(url);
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
  if (entry && --entry.refs === 0 && entry.url !== undefined) {
    cache.delete(id);
    if (entry.url) URL.revokeObjectURL(entry.url);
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
