import type { QueryClient } from '@tanstack/react-query';
import { toast } from 'sonner';
import { api, ApiError, errorMessage, latestPictures, type BatchImageResult, type Picture } from './api';

export async function copyTextToClipboard(text: string, label = '链接已复制') {
  try {
    await navigator.clipboard.writeText(text);
    toast.success(label);
    return true;
  } catch {
    toast.error('未能自动复制，请选中下方文本手动复制');
    return false;
  }
}

export function invalidateImageQueries(client: QueryClient) {
  return Promise.all(
    [
      'images',
      'trash',
      'all-images',
      'me',
      'albums',
      'images-timeline',
      'smart-albums',
      'admin-overview',
    ].map((key) => client.invalidateQueries({ queryKey: [key] })),
  );
}

export async function trashPictures(
  pictures: Picture[],
  client: QueryClient,
  removeImage: (id: string) => void,
) {
  const ids = pictures.map((item) => item.id);
  try {
    if (ids.length === 1) {
      try {
        await api(`/images/${ids[0]}/trash`, 'POST');
        toast.success('图片已移入回收站');
      } catch (error) {
        if (!(error instanceof ApiError && error.status === 404)) throw error;
        toast.info('图片已在回收站或不存在，已同步记录');
      }
    } else {
      const { processed, skipped } = await api<BatchImageResult>('/images/batch', 'POST', {
        action: 'trash',
        ids,
      });
      if (skipped) {
        toast.warning(`已移入回收站 ${processed} 张，跳过 ${skipped} 张`);
      } else {
        toast.success(`已将 ${processed} 张图片移入回收站`);
      }
    }
    ids.forEach(removeImage);
    return ids;
  } finally {
    await Promise.all([
      invalidateImageQueries(client),
      client.invalidateQueries({ queryKey: ['my-shares'] }),
    ]);
  }
}

export function pictureHasAlbum(picture: Picture, albumId: string): boolean {
  if (picture.album_ids && picture.album_ids.length > 0) {
    return picture.album_ids.includes(albumId);
  }
  return picture.album_id === albumId;
}

export async function addPictureToAlbum(
  picture: Picture,
  albumId: string,
  client: QueryClient,
): Promise<Picture> {
  await api<BatchImageResult>('/images/batch', 'POST', {
    action: 'add_album',
    ids: [picture.id],
    album_id: albumId,
  });
  const prior =
    picture.album_ids && picture.album_ids.length > 0
      ? picture.album_ids
      : picture.album_id
        ? [picture.album_id]
        : [];
  const nextIds = prior.includes(albumId) ? prior : [...prior, albumId];
  await Promise.all([
    client.invalidateQueries({ queryKey: ['images'] }),
    client.invalidateQueries({ queryKey: ['albums'] }),
  ]);
  return {
    ...picture,
    album_id: picture.album_id ?? albumId,
    album_ids: nextIds,
  };
}

export async function downloadZipArchive(
  path: string,
  method: 'GET' | 'POST' = 'GET',
  body?: unknown,
  fallbackFilename = 'piccove-images.zip',
) {
  const href = `/api/v1${path}`;
  if (method === 'GET') {
    const link = document.createElement('a');
    link.href = href;
    link.download = fallbackFilename;
    document.body.appendChild(link);
    link.click();
    link.remove();
    return;
  }
  const ids =
    body && typeof body === 'object' && 'ids' in body && Array.isArray((body as { ids?: unknown }).ids)
      ? ((body as { ids: string[] }).ids)
      : null;
  if (!ids || ids.length === 0) {
    throw new ApiError('没有可打包下载的图片', 400);
  }
  let frame = document.getElementById('piccove-zip-dl-frame') as HTMLIFrameElement | null;
  if (!frame) {
    frame = document.createElement('iframe');
    frame.id = 'piccove-zip-dl-frame';
    frame.name = 'piccove-zip-dl-frame';
    frame.style.display = 'none';
    document.body.appendChild(frame);
  }
  const form = document.createElement('form');
  form.method = 'POST';
  form.action = href;
  form.target = 'piccove-zip-dl-frame';
  form.style.display = 'none';
  const input = document.createElement('input');
  input.type = 'hidden';
  input.name = 'ids';
  input.value = ids.join(',');
  form.appendChild(input);
  document.body.appendChild(form);
  form.submit();
  form.remove();
}

export async function deletePictures(
  pictures: Picture[],
  client: QueryClient,
  removeImage: (id: string) => void,
  all = false,
) {
  const ids = pictures.map((item) => item.id);
  let removed = ids;
  try {
    if (ids.length === 1) {
      try {
        await api(`/images/${ids[0]}`, 'DELETE');
        toast.success('图片已永久删除');
      } catch (error) {
        if (!(error instanceof ApiError && error.status === 404)) {
          const [latest] = await latestPictures([pictures[0]], all).catch(() => []);
          if (latest?.deleted_at) removeImage(ids[0]);
          throw error;
        }
        toast.info('图片已不存在，已同步记录');
      }
    } else {
      const { processed, skipped } = await api<BatchImageResult>('/images/batch', 'POST', {
        action: 'delete',
        ids,
      });
      if (skipped) {
        toast.warning(`已删除 ${processed} 张，跳过 ${skipped} 张（图片已不存在或不可删除）`);
        // The batch response contains counts only. Reconcile IDs before removing upload results.
        removed = [];
        try {
          const latest = await latestPictures(pictures, all);
          removed = latest.filter((item) => item.deleted_at).map((item) => item.id);
        } catch (error) {
          toast.error(`未能核对具体图片，已保留本地上传记录：${errorMessage(error)}`);
        }
      } else {
        toast.success(`已永久删除 ${processed} 张图片`);
      }
    }
    removed.forEach(removeImage);
    return removed;
  } finally {
    await Promise.all([
      invalidateImageQueries(client),
      client.invalidateQueries({ queryKey: ['my-shares'] }),
      ...(all ? [client.invalidateQueries({ queryKey: ['users'] })] : []),
    ]);
  }
}

export function invalidateShareQueries(client: QueryClient, kind?: 'image' | 'album', id?: string) {
  const keys: string[][] = [['my-shares']];
  if (kind !== 'album') keys.push(['images'], id ? ['image-shares', id] : ['image-shares']);
  if (kind !== 'image') keys.push(id ? ['album-shares', id] : ['album-shares']);
  return Promise.all(keys.map((queryKey) => client.invalidateQueries({ queryKey })));
}

export async function setPictureFavorite(
  client: QueryClient,
  pictures: Picture[],
  value: boolean,
  batch = false,
) {
  if (batch) {
    const { processed, skipped } = await api<BatchImageResult>('/images/batch', 'POST', {
      action: 'favorite',
      ids: pictures.map((item) => item.id),
      is_favorite: value,
    });
    const message = `已${value ? '收藏' : '取消收藏'} ${processed} 张图片`;
    if (skipped) toast.warning(`${message}，跳过 ${skipped} 张`);
    else toast.success(message);
  } else {
    await api(`/images/${pictures[0].id}`, 'PATCH', { is_favorite: value });
    toast.success(value ? '已收藏' : '已取消收藏');
  }
  await client.invalidateQueries({ queryKey: ['images'] });
}
