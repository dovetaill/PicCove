import { useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { Copy, Lock, QrCode, Trash2 } from 'lucide-react';
import { toast } from 'sonner';
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import { api, errorMessage, type MySharesResponse, type ImageShareItem } from '@/lib/api';
import { copyTextToClipboard, invalidateShareQueries } from '@/lib/image-actions';
import { UrlQrDialog } from './share-qr-dialog';

export function ShareLinkRow({
  share,
  title,
  thumbnail,
  busy,
  onRevoke,
}: {
  share: ImageShareItem;
  title?: string;
  thumbnail?: string;
  busy: boolean;
  onRevoke: () => void;
}) {
  const minutes = share.expires_at
    ? Math.max(0, Math.ceil((Date.parse(share.expires_at) - Date.now()) / 60000))
    : null;
  const lifetime =
    minutes === null
      ? '长期有效'
      : minutes >= 1440
        ? `剩余 ${Math.floor(minutes / 1440)} 天`
        : minutes >= 60
          ? `剩余 ${Math.floor(minutes / 60)} 小时`
          : `剩余 ${minutes} 分钟`;
  const [qrOpen, setQrOpen] = useState(false);
  return (
    <li className="flex flex-wrap sm:flex-nowrap items-center gap-2.5 border-b py-3 last:border-0 min-w-0">
      {thumbnail && (
        <img src={thumbnail} alt="" loading="lazy" className="size-12 shrink-0 rounded-md object-cover" />
      )}
      <div className="min-w-0 flex-1 basis-44">
        {title && <p className="truncate text-sm font-medium">{title}</p>}
        <code className="block truncate select-all text-xs" title={share.url}>
          {share.url}
        </code>
        <p className="flex flex-wrap items-center gap-1.5 text-xs text-muted-foreground" title={share.expires_at ?? undefined}>
          {share.has_password && (
            <Badge size="xs" variant="info" appearance="light">
              <Lock className="size-2.5" />
              密码保护
            </Badge>
          )}
          {share.allow_download === false && (
            <Badge size="xs" variant="secondary" appearance="light">
              禁止下载
            </Badge>
          )}
          <span>
            {lifetime} ·{' '}
            {share.max_views == null
              ? '不限次数'
              : `剩余 ${Math.max(0, share.max_views - (share.view_count ?? 0))} 次`}
          </span>
        </p>
      </div>
      <div className="flex items-center gap-1 shrink-0 ms-auto">
        <Button size="sm" variant="ghost" onClick={() => setQrOpen(true)} aria-label={`二维码 ${title || share.url}`}>
          <QrCode />
          二维码
        </Button>
        <Button size="sm" variant="ghost" onClick={() => void copyTextToClipboard(share.url)}>
          <Copy />
          复制
        </Button>
        <Button size="sm" variant="ghost" className="text-destructive" disabled={busy} onClick={onRevoke}>
          撤销
        </Button>
      </div>
      <UrlQrDialog url={qrOpen ? share.url : null} title={title} onClose={() => setQrOpen(false)} />
    </li>
  );
}

export function MySharesDialog({
  open,
  onOpenChange,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
}) {
  const client = useQueryClient();
  const [confirmAll, setConfirmAll] = useState(false);
  const shares = useQuery({
    queryKey: ['my-shares'],
    queryFn: ({ signal }) => api<MySharesResponse>('/me/shares', 'GET', undefined, signal),
    enabled: open,
  });
  const revoke = useMutation({
    mutationFn: (path: string | null) =>
      path ? api(path, 'DELETE') : api('/me/shares/revoke-all', 'POST'),
    onSuccess: async (_, path) => {
      setConfirmAll(false);
      await invalidateShareQueries(client);
      toast.success(path ? '分享链接已撤销' : '全部私密外链已撤销');
    },
    onError: (error) => toast.error(errorMessage(error)),
  });
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-h-[85dvh] overflow-y-auto sm:max-w-xl">
        <DialogHeader>
          <DialogTitle>我的分享</DialogTitle>
          <DialogDescription>管理当前有效的图片与相册私密链接。</DialogDescription>
        </DialogHeader>
        {shares.isPending ? (
          <p role="status">正在加载分享…</p>
        ) : shares.isError ? (
          <div role="alert">
            {errorMessage(shares.error)}{' '}
            <Button variant="outline" size="sm" onClick={() => void shares.refetch()}>
              重试
            </Button>
          </div>
        ) : (
          <>
            <section>
              <h3 className="font-semibold">单图私密分享</h3>
              {shares.data.image_shares.length ? (
                <ul>
                  {shares.data.image_shares.map((share) => (
                    <ShareLinkRow
                      key={share.id}
                      share={share}
                      title={share.original_name}
                      thumbnail={share.thumbnail_url}
                      busy={revoke.isPending}
                      onRevoke={() => revoke.mutate(`/images/${share.image_id}/shares/${share.id}`)}
                    />
                  ))}
                </ul>
              ) : (
                <p className="py-3 text-sm text-muted-foreground">暂无有效的单图分享</p>
              )}
            </section>
            <section>
              <h3 className="font-semibold">相册私密分享</h3>
              {shares.data.album_shares.length ? (
                <ul>
                  {shares.data.album_shares.map((share) => (
                    <ShareLinkRow
                      key={share.id}
                      share={share}
                      title={share.album_name || share.album_id}
                      busy={revoke.isPending}
                      onRevoke={() => revoke.mutate(`/albums/${share.album_id}/shares/${share.id}`)}
                    />
                  ))}
                </ul>
              ) : (
                <p className="py-3 text-sm text-muted-foreground">暂无有效的相册分享</p>
              )}
            </section>
            <Button
              variant="destructive"
              disabled={
                revoke.isPending || (!shares.data.image_shares.length && !shares.data.album_shares.length)
              }
              onClick={() => setConfirmAll(true)}
            >
              <Trash2 />
              一键撤销全部外链
            </Button>
          </>
        )}
        <AlertDialog open={confirmAll} onOpenChange={setConfirmAll}>
          <AlertDialogContent>
            <AlertDialogHeader>
              <AlertDialogTitle>撤销全部私密外链？</AlertDialogTitle>
              <AlertDialogDescription>
                所有已分享的单图与相册私密链接都将失效，无法恢复。
              </AlertDialogDescription>
            </AlertDialogHeader>
            <AlertDialogFooter>
              <AlertDialogCancel disabled={revoke.isPending}>取消</AlertDialogCancel>
              <AlertDialogAction
                variant="destructive"
                disabled={revoke.isPending}
                onClick={(e) => {
                  e.preventDefault();
                  revoke.mutate(null);
                }}
              >
                确认撤销全部
              </AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>
      </DialogContent>
    </Dialog>
  );
}
