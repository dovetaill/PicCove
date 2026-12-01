import { useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { toast } from 'sonner';
import { Button } from '@/components/ui/button';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import { ShareLinkRow } from '@/features/gallery/my-shares-dialog';
import {
  buildSharePayload,
  ShareConfigBuilder,
  type SharePresetKey,
} from '@/features/gallery/share-config-popover';
import { api, errorMessage, type Album, type AlbumShareItem } from '@/lib/api';
import { copyTextToClipboard, invalidateShareQueries } from '@/lib/image-actions';

export function AlbumShareDialog({ album, onClose }: { album: Album; onClose: () => void }) {
  const [preset, setPreset] = useState<SharePresetKey>('24h');
  const [duration, setDuration] = useState(1);
  const [unit, setUnit] = useState<'minutes' | 'hours' | 'days' | 'forever'>('days');
  const [views, setViews] = useState('');
  const [password, setPassword] = useState('');
  const [allowDownload, setAllowDownload] = useState(true);
  const client = useQueryClient();
  const path = `/albums/${album.id}/shares`;
  const shares = useQuery({
    queryKey: ['album-shares', album.id],
    queryFn: ({ signal }) => api<AlbumShareItem[]>(path, 'GET', undefined, signal),
  });
  const change = useMutation({
    mutationFn: async (revokeId?: string) => {
      if (revokeId) {
        await api(`${path}/${revokeId}`, 'DELETE');
        return;
      }
      const payload = buildSharePayload(
        preset,
        duration,
        unit,
        views,
        'direct',
        password,
        allowDownload,
      );
      delete payload.read_mode;
      return api<AlbumShareItem>(path, 'POST', payload);
    },
    onSuccess: async (created) => {
      if (created) {
        setPassword('');
        await copyTextToClipboard(created.url, '相册分享链接已生成并复制');
      } else {
        toast.success('相册分享链接已撤销');
      }
      await invalidateShareQueries(client, 'album', album.id);
    },
    onError: (error) => toast.error(errorMessage(error)),
  });
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
    >
      <DialogContent className="max-h-[85dvh] overflow-y-auto sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>私密分享相册</DialogTitle>
          <DialogDescription>持有链接的访客可浏览「{album.name}」，支持可选提取码与整本 ZIP 下载。</DialogDescription>
        </DialogHeader>
        <ShareConfigBuilder
          album
          preset={preset}
          onPresetChange={setPreset}
          customDuration={duration}
          onCustomDurationChange={setDuration}
          customUnit={unit}
          onCustomUnitChange={setUnit}
          customMaxViews={views}
          onCustomMaxViewsChange={setViews}
          password={password}
          onPasswordChange={setPassword}
          allowDownload={allowDownload}
          onAllowDownloadChange={setAllowDownload}
        />
        <Button disabled={change.isPending} onClick={() => change.mutate(undefined)}>
          生成并复制相册链接
        </Button>
        <h3 className="text-sm font-semibold">有效分享链接</h3>
        {shares.isPending ? (
          <p role="status">正在加载…</p>
        ) : shares.isError ? (
          <div role="alert">
            {errorMessage(shares.error)}{' '}
            <Button size="sm" variant="outline" onClick={() => void shares.refetch()}>
              重试
            </Button>
          </div>
        ) : shares.data.length ? (
          <ul>
            {shares.data.map((share) => (
              <ShareLinkRow
                key={share.id}
                share={share}
                busy={change.isPending}
                onRevoke={() => change.mutate(share.id)}
              />
            ))}
          </ul>
        ) : (
          <p className="text-sm text-muted-foreground">暂无有效的相册分享</p>
        )}
      </DialogContent>
    </Dialog>
  );
}
