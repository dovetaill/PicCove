import { useEffect, useRef, useState } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import {
  ArrowLeft,
  ArrowRight,
  Clock,
  Maximize2,
  RotateCcw,
  Search,
  Trash2,
  X,
} from 'lucide-react';
import { useSearchParams } from 'react-router-dom';
import { toast } from 'sonner';
import {
  Toolbar,
  ToolbarActions,
  ToolbarHeading,
} from '@/components/layout/page-toolbar';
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
import { Card, CardContent } from '@/components/ui/card';
import { Checkbox } from '@/components/ui/checkbox';
import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import { Skeleton } from '@/components/ui/skeleton';
import {
  api,
  errorMessage,
  size,
  useMe,
  type BatchImageResult,
  type Picture,
  type TrashPageResponse,
} from '@/lib/api';
import { invalidateImageQueries } from '@/lib/image-actions';
import { cn, formatDateTime } from '@/lib/utils';

function formatRemainingDays(item: Picture, retentionDays: number): string {
  const purgeMs = item.purge_at
    ? Date.parse(item.purge_at)
    : item.trashed_at
      ? Date.parse(item.trashed_at) + retentionDays * 86_400_000
      : NaN;
  if (Number.isNaN(purgeMs)) return `${retentionDays} 天后清理`;
  const diffHours = Math.max(0, (purgeMs - Date.now()) / 3_600_000);
  if (diffHours < 1) return '即将清理';
  if (diffHours < 24) return `剩余 ${Math.ceil(diffHours)} 小时`;
  return `剩余 ${Math.ceil(diffHours / 24)} 天`;
}

export function TrashPage() {
  const me = useMe();
  const client = useQueryClient();
  const [searchParams, setSearchParams] = useSearchParams();
  const page = Math.max(1, Number(searchParams.get('page')) || 1);
  const queryText = searchParams.get('q') || '';
  const [searchInput, setSearchInput] = useState(queryText);
  const searchTimer = useRef<number | undefined>(undefined);
  const [selected, setSelected] = useState<string[]>([]);
  const [purgingIds, setPurgingIds] = useState<string[]>([]);
  const [confirmEmpty, setConfirmEmpty] = useState(false);
  const [previewItem, setPreviewItem] = useState<Picture | null>(null);
  const [busy, setBusy] = useState(false);

  const ownerId = me.data?.user.id || '';
  const params = new URLSearchParams({ page: String(page) });
  if (queryText) params.set('q', queryText);

  const trash = useQuery({
    queryKey: ['trash', ownerId, page, queryText],
    queryFn: () => api<TrashPageResponse>(`/trash?${params.toString()}`),
  });

  useEffect(() => {
    setSearchInput(queryText);
    return () => window.clearTimeout(searchTimer.current);
  }, [queryText]);

  useEffect(() => {
    setSelected([]);
  }, [page, queryText]);

  const items = trash.data?.items ?? [];
  const retentionDays = trash.data?.retention_days ?? 30;
  const trashBytes = trash.data?.trash_bytes ?? 0;
  const totalCount = trash.data?.total ?? 0;
  const chosen = items.filter((item) => selected.includes(item.id));

  useEffect(() => {
    if (!trash.isPending && !trash.isFetching && !trash.isError && page > 1 && items.length === 0) {
      const next = new URLSearchParams(searchParams);
      if (page - 1 <= 1) next.delete('page');
      else next.set('page', String(page - 1));
      setSearchParams(next, { replace: true });
    }
  }, [trash.isPending, trash.isFetching, trash.isError, page, items.length, searchParams, setSearchParams]);

  function handleSearchChange(value: string) {
    setSearchInput(value);
    window.clearTimeout(searchTimer.current);
    searchTimer.current = window.setTimeout(() => {
      const next = new URLSearchParams(searchParams);
      next.delete('page');
      if (value.trim()) next.set('q', value.trim());
      else next.delete('q');
      setSearchParams(next, { replace: true });
    }, 250);
  }

  async function handleRestore(ids: string[]) {
    if (!ids.length || busy) return;
    setBusy(true);
    try {
      const res = await api<BatchImageResult>('/trash/restore', 'POST', { ids });
      setSelected((prev) => prev.filter((id) => !ids.includes(id)));
      await Promise.all([
        invalidateImageQueries(client),
        client.invalidateQueries({ queryKey: ['my-shares'] }),
      ]);
      toast.success(`已恢复 ${res.processed} 张图片至原位置`);
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      setBusy(false);
    }
  }

  async function handlePurgeConfirmed() {
    if (!purgingIds.length || busy) return;
    setBusy(true);
    try {
      const res = await api<BatchImageResult>('/trash/purge', 'POST', { ids: purgingIds });
      setSelected((prev) => prev.filter((id) => !purgingIds.includes(id)));
      setPurgingIds([]);
      await invalidateImageQueries(client);
      toast.success(`已彻底删除 ${res.processed} 张图片并释放空间`);
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      setBusy(false);
    }
  }

  async function handleEmptyTrash() {
    if (busy) return;
    setBusy(true);
    try {
      const res = await api<{ deleted: number }>('/trash', 'DELETE');
      setSelected([]);
      setConfirmEmpty(false);
      await invalidateImageQueries(client);
      toast.success(`回收站已清空，共释放 ${res.deleted} 张图片空间`);
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="container space-y-5 pb-20">
      <Toolbar>
        <ToolbarHeading
          title="回收站"
          description={`移入回收站的图片将在保留 ${retentionDays} 天后自动彻底清除；期间外链与分享暂停访问，恢复后自动还原相册归属`}
          badge={
            totalCount > 0 ? (
              <Badge variant="secondary" appearance="light" size="sm">
                {totalCount} 张 · 占用 {size(trashBytes)}
              </Badge>
            ) : undefined
          }
        />
        <ToolbarActions>
          {totalCount > 0 && (
            <Button
              variant="destructive"
              size="sm"
              disabled={busy}
              onClick={() => setConfirmEmpty(true)}
            >
              <Trash2 />
              清空回收站
            </Button>
          )}
        </ToolbarActions>
      </Toolbar>

      <Card>
        <CardContent className="p-3 sm:px-4 flex flex-wrap items-center justify-between gap-3">
          <div className="flex flex-wrap items-center gap-2.5 flex-1 min-w-0">
            <label className="inline-flex items-center gap-2 text-xs font-medium text-secondary-foreground cursor-pointer select-none pe-1 shrink-0">
              <Checkbox
                size="sm"
                disabled={busy || items.length === 0}
                checked={items.length > 0 && chosen.length === items.length}
                onCheckedChange={(v) =>
                  setSelected(v === true ? items.map((i) => i.id) : [])
                }
                aria-label="选择本页"
              />
              全选本页
            </label>

            <div className="relative flex-1 min-w-[180px] max-w-[280px]">
              <Search className="size-3.5 text-muted-foreground absolute start-2.5 top-1/2 -translate-y-1/2" />
              <Input
                variant="sm"
                value={searchInput}
                maxLength={200}
                onChange={(e) => handleSearchChange(e.target.value)}
                placeholder="搜索回收站图片名称…"
                aria-label="搜索回收站图片"
                className="ps-8 pe-7"
              />
              {searchInput && (
                <button
                  type="button"
                  onClick={() => handleSearchChange('')}
                  aria-label="清空搜索"
                  className="cursor-pointer absolute end-2 top-1/2 -translate-y-1/2 text-muted-foreground hover:text-foreground"
                >
                  <X className="size-3.5" />
                </button>
              )}
            </div>
          </div>

          <p className="text-xs text-muted-foreground flex items-center gap-1.5">
            <Clock className="size-3.5 shrink-0" />
            彻底删除后才会释放存储配额
          </p>
        </CardContent>
      </Card>

      {trash.isPending ? (
        <div className="grid grid-cols-2 sm:grid-cols-3 lg:grid-cols-4 xl:grid-cols-5 gap-4">
          {Array.from({ length: 8 }).map((_, idx) => (
            <Card key={idx} className="overflow-hidden">
              <Skeleton className="aspect-[4/3] w-full rounded-none" />
              <CardContent className="p-3 space-y-2">
                <Skeleton className="h-4 w-3/4" />
                <Skeleton className="h-3 w-1/2" />
              </CardContent>
            </Card>
          ))}
        </div>
      ) : trash.isError ? (
        <Card>
          <CardContent className="py-12 text-center space-y-3" role="alert">
            <p className="text-sm text-destructive">{errorMessage(trash.error)}</p>
            <Button variant="outline" onClick={() => void trash.refetch()}>
              重试
            </Button>
          </CardContent>
        </Card>
      ) : items.length === 0 ? (
        <Card>
          <CardContent className="py-16 flex flex-col items-center text-center gap-3">
            <span className="flex size-12 items-center justify-center rounded-2xl bg-muted text-muted-foreground">
              <Trash2 className="size-6" />
            </span>
            <div className="space-y-1">
              <h2 className="text-base font-semibold text-mono">
                {queryText ? '未找到匹配的回收站图片' : '回收站是空的'}
              </h2>
              <p className="text-sm text-muted-foreground">
                {queryText
                  ? '请尝试更换搜索关键词'
                  : `从图库或相册移入回收站的图片会在此保留 ${retentionDays} 天，方便误删找回`}
              </p>
            </div>
          </CardContent>
        </Card>
      ) : (
        <div className="grid grid-cols-2 sm:grid-cols-3 lg:grid-cols-4 xl:grid-cols-5 gap-4">
          {items.map((item) => {
            const isSelected = selected.includes(item.id);
            const restricted =
              ['blocked', 'review'].includes(item.moderation_status) &&
              !me.data?.user.is_admin;
            return (
              <Card
                key={item.id}
                className={cn(
                  'group overflow-hidden transition-all',
                  isSelected ? 'ring-2 ring-primary border-primary' : 'hover:border-primary/40',
                )}
              >
                <div className="relative aspect-[4/3] bg-muted/60 overflow-hidden flex items-center justify-center">
                  {restricted ? (
                    <span className="text-xs text-muted-foreground px-3 text-center">
                      {item.moderation_reason || '受审核限制'}
                    </span>
                  ) : (
                    <button
                      type="button"
                      onClick={() => setPreviewItem(item)}
                      aria-label={`预览 ${item.original_name}`}
                      className="cursor-pointer group/thumb relative h-full w-full focus-visible:outline-hidden"
                    >
                      <img
                        src={item.thumbnail_url}
                        alt={item.original_name}
                        loading="lazy"
                        className="h-full w-full object-cover opacity-90 transition-transform duration-200 group-hover/thumb:scale-105"
                      />
                      <span className="absolute inset-0 flex items-center justify-center bg-black/0 group-hover/thumb:bg-black/20 transition-colors">
                        <Maximize2 className="size-4 text-white opacity-0 group-hover/thumb:opacity-100 drop-shadow-xs transition-opacity" />
                      </span>
                    </button>
                  )}

                  <div className="absolute start-0.5 top-0.5 z-10">
                    <button
                      type="button"
                      role="checkbox"
                      aria-checked={isSelected}
                      aria-label={`选择 ${item.original_name}`}
                      disabled={busy}
                      onClick={() =>
                        setSelected((prev) =>
                          prev.includes(item.id)
                            ? prev.filter((id) => id !== item.id)
                            : [...prev, item.id],
                        )
                      }
                      className="cursor-pointer flex size-11 items-center justify-center focus-visible:outline-hidden"
                    >
                      <span
                        className={cn(
                          'flex size-6 items-center justify-center rounded-md border shadow-xs transition-colors',
                          isSelected
                            ? 'bg-primary border-primary text-primary-foreground'
                            : 'bg-background/90 backdrop-blur-xs border-border hover:border-primary',
                        )}
                      >
                        {isSelected && (
                          <svg
                            viewBox="0 0 14 14"
                            className="size-3.5 fill-none stroke-current stroke-[2.2]"
                          >
                            <path d="M2.5 7.5L5.5 10.5L11.5 3.5" />
                          </svg>
                        )}
                      </span>
                    </button>
                  </div>

                  <Badge
                    size="xs"
                    variant="warning"
                    className="absolute end-2 top-2 shadow-xs"
                  >
                    {formatRemainingDays(item, retentionDays)}
                  </Badge>
                </div>

                <CardContent className="p-3 space-y-2.5">
                  <div className="min-w-0">
                    <p
                      className="text-xs font-medium text-mono truncate"
                      title={item.original_name}
                    >
                      {item.original_name}
                    </p>
                    <p className="text-[11px] text-muted-foreground tabular-nums mt-0.5 truncate">
                      {size(item.size_bytes)} · 删除于 {formatDateTime(item.trashed_at || undefined)}
                    </p>
                  </div>

                  <div className="flex flex-wrap items-center gap-1.5">
                    <Button
                      size="sm"
                      variant="outline"
                      disabled={busy}
                      className="flex-1 min-w-0 h-7 px-2 text-xs"
                      onClick={() => void handleRestore([item.id])}
                    >
                      <RotateCcw className="size-3 shrink-0" />
                      恢复
                    </Button>
                    <Button
                      size="sm"
                      variant="destructive"
                      disabled={busy}
                      className="flex-1 min-w-0 h-7 px-2 text-xs"
                      onClick={() => setPurgingIds([item.id])}
                    >
                      <Trash2 className="size-3 shrink-0" />
                      彻底删除
                    </Button>
                  </div>
                </CardContent>
              </Card>
            );
          })}
        </div>
      )}

      {(page > 1 || !!trash.data?.has_more) && (
        <div className="flex items-center justify-center gap-3 pt-2">
          <Button
            size="sm"
            variant="outline"
            disabled={busy || page <= 1}
            onClick={() => {
              const next = new URLSearchParams(searchParams);
              if (page - 1 <= 1) next.delete('page');
              else next.set('page', String(page - 1));
              setSearchParams(next);
            }}
          >
            <ArrowLeft />
            上一页
          </Button>
          <span className="text-xs text-muted-foreground tabular-nums">第 {page} 页</span>
          <Button
            size="sm"
            variant="outline"
            disabled={busy || !trash.data?.has_more}
            onClick={() => {
              const next = new URLSearchParams(searchParams);
              next.set('page', String(page + 1));
              setSearchParams(next);
            }}
          >
            下一页
            <ArrowRight />
          </Button>
        </div>
      )}

      {chosen.length > 0 && (
        <div className="fixed bottom-5 start-1/2 -translate-x-1/2 z-40 max-w-[calc(100vw-24px)] rounded-2xl border border-border bg-card/95 backdrop-blur-md px-4 py-2.5 shadow-xl flex flex-wrap items-center gap-2">
          <Badge variant="primary" size="md" className="me-1">
            已选 {chosen.length} 张
          </Badge>
          <Button
            size="sm"
            variant="outline"
            disabled={busy}
            onClick={() => void handleRestore(chosen.map((i) => i.id))}
          >
            <RotateCcw />
            恢复所选
          </Button>
          <Button
            size="sm"
            variant="destructive"
            disabled={busy}
            onClick={() => setPurgingIds(chosen.map((i) => i.id))}
          >
            <Trash2 />
            彻底删除
          </Button>
          <Button size="sm" variant="ghost" disabled={busy} onClick={() => setSelected([])}>
            取消
          </Button>
        </div>
      )}

      <AlertDialog
        open={purgingIds.length > 0}
        onOpenChange={(open) => {
          if (!open && !busy) setPurgingIds([]);
        }}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>彻底删除 {purgingIds.length} 张图片？</AlertDialogTitle>
            <AlertDialogDescription>
              彻底删除后物理文件将立即销毁并释放存储配额，不可再次恢复。
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel disabled={busy}>取消</AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              disabled={busy}
              onClick={(e) => {
                e.preventDefault();
                void handlePurgeConfirmed();
              }}
            >
              {busy ? '正在销毁…' : '确认彻底删除'}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>

      <AlertDialog
        open={confirmEmpty}
        onOpenChange={(open) => {
          if (!open && !busy) setConfirmEmpty(false);
        }}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>清空回收站全部 {totalCount} 张图片？</AlertDialogTitle>
            <AlertDialogDescription>
              所有在回收站中的图片都将被永久销毁并立即释放 {size(trashBytes)} 存储配额，此操作不可撤销。
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel disabled={busy}>取消</AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              disabled={busy}
              onClick={(e) => {
                e.preventDefault();
                void handleEmptyTrash();
              }}
            >
              {busy ? '正在清空…' : '确认清空回收站'}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>

      <Dialog
        open={!!previewItem}
        onOpenChange={(open) => {
          if (!open) setPreviewItem(null);
        }}
      >
        <DialogContent className="sm:max-w-2xl">
          <DialogHeader>
            <DialogTitle className="truncate">
              回收站预览 · {previewItem?.original_name}
            </DialogTitle>
          </DialogHeader>
          {previewItem && (
            <>
              <div className="flex items-center justify-center max-h-[65dvh] overflow-hidden rounded-xl bg-muted/50 p-2">
                <img
                  src={previewItem.thumbnail_url}
                  alt={previewItem.original_name}
                  className="max-h-[60dvh] max-w-full object-contain rounded-lg"
                />
              </div>
              <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
                <span>
                  {size(previewItem.size_bytes)} · {previewItem.width} × {previewItem.height}
                  {previewItem.media_kind === 'video' ? ' · 视频（恢复后可播放原片）' : ''}
                </span>
                <span>{formatRemainingDays(previewItem, retentionDays)}</span>
              </div>
              <DialogFooter>
                <Button
                  type="button"
                  variant="outline"
                  disabled={busy}
                  onClick={() => {
                    const id = previewItem.id;
                    setPreviewItem(null);
                    void handleRestore([id]);
                  }}
                >
                  <RotateCcw />
                  恢复此项
                </Button>
                <Button
                  type="button"
                  variant="destructive"
                  disabled={busy}
                  onClick={() => {
                    const id = previewItem.id;
                    setPreviewItem(null);
                    setPurgingIds([id]);
                  }}
                >
                  <Trash2 />
                  彻底删除
                </Button>
              </DialogFooter>
            </>
          )}
        </DialogContent>
      </Dialog>
    </div>
  );
}
