import { useEffect, useRef, useState } from 'react';
import { useQueryClient } from '@tanstack/react-query';
import {
  ChevronLeft,
  ChevronRight,
  Copy,
  Download,
  ExternalLink,
  Info,
  Pause,
  Play,
  RotateCcw,
  RotateCw,
  Sparkles,
  Star,
  X,
  ZoomIn,
  ZoomOut,
} from 'lucide-react';
import { Link } from 'react-router-dom';
import { toast } from 'sonner';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogTitle } from '@/components/ui/dialog';
import {
  api,
  canUseAiReference,
  errorMessage,
  imageLink,
  REVIEW_LABELS,
  reviewBadgeVariant,
  sharingProblem,
  size,
  useMe,
  type Picture,
} from '@/lib/api';
import {
  copyTextToClipboard,
  invalidateImageQueries,
  setPictureFavorite,
} from '@/lib/image-actions';
import { cn } from '@/lib/utils';

function appendCacheVersion(url: string, rev: number): string {
  if (!rev) return url;
  return `${url}${url.includes('?') ? '&' : '?'}v=${rev}`;
}

function ProgressiveImage({
  picture,
  scale,
  offset,
  revision,
}: {
  picture: Picture;
  scale: number;
  offset: { x: number; y: number };
  revision: number;
}) {
  const [status, setStatus] = useState<'loading' | 'ready' | 'error'>('loading');
  const fullSrc = appendCacheVersion(picture.url, revision);
  const thumbSrc = picture.thumbnail_url
    ? appendCacheVersion(picture.thumbnail_url, revision)
    : '';

  return (
    <div
      style={{
        transform: `translate3d(${offset.x}px, ${offset.y}px, 0) scale(${scale})`,
        transition: scale === 1 ? 'transform 180ms ease-out' : 'none',
      }}
      className="relative size-full overflow-visible will-change-transform pointer-events-none"
    >
      {thumbSrc && (
        <img
          src={thumbSrc}
          alt=""
          aria-hidden="true"
          draggable={false}
          className={`absolute inset-0 size-full object-contain blur-sm transition-opacity duration-300 ${status === 'ready' ? 'opacity-0' : 'opacity-100'}`}
        />
      )}
      <img
        src={fullSrc}
        alt={picture.original_name}
        draggable={false}
        onLoad={() => setStatus('ready')}
        onError={() => setStatus('error')}
        className={`absolute inset-0 size-full object-contain transition-opacity duration-300 ${status === 'ready' ? 'opacity-100' : 'opacity-0'}`}
      />
      {status === 'error' && (
        <p
          role="alert"
          className="absolute inset-x-0 bottom-2 text-center text-sm text-white"
        >
          原图加载失败
        </p>
      )}
    </div>
  );
}

export function LightboxDialog({
  items,
  activeId,
  onSelectId,
  onInspect,
  onOpenLinks,
  onUpdated,
}: {
  items: Picture[];
  activeId: string | null;
  onSelectId: (id: string | null) => void;
  onInspect?: (picture: Picture) => void;
  onOpenLinks?: (picture: Picture) => void;
  onUpdated?: (picture: Picture) => void;
}) {
  const me = useMe();
  const client = useQueryClient();
  const index = activeId ? items.findIndex((i) => i.id === activeId) : -1;
  const current = index >= 0 ? items[index] : null;
  const video = current?.media_kind === 'video';
  const hasPrev = index > 0;
  const hasNext = index >= 0 && index < items.length - 1;

  const [scale, setScale] = useState(1);
  const [offset, setOffset] = useState({ x: 0, y: 0 });
  const [dragging, setDragging] = useState(false);
  const dragStartRef = useRef<{ x: number; y: number; ox: number; oy: number } | null>(null);
  const [slideshow, setSlideshow] = useState(false);
  const [rotating, setRotating] = useState(false);
  const [revisions, setRevisions] = useState<Record<string, number>>({});

  useEffect(() => {
    setScale(1);
    setOffset({ x: 0, y: 0 });
    setDragging(false);
    dragStartRef.current = null;
  }, [activeId]);

  useEffect(() => {
    if (!current) setSlideshow(false);
  }, [current]);

  useEffect(() => {
    if (!slideshow || !current || items.length <= 1) return;
    const timer = window.setInterval(() => {
      const nextIdx = index + 1 < items.length ? index + 1 : 0;
      onSelectId(items[nextIdx].id);
    }, 3500);
    return () => window.clearInterval(timer);
  }, [slideshow, current, index, items, onSelectId]);

  useEffect(() => {
    if (!current) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.target instanceof HTMLVideoElement) return;
      if (e.key === 'ArrowLeft' && hasPrev) {
        e.preventDefault();
        onSelectId(items[index - 1].id);
      } else if (e.key === 'ArrowRight' && hasNext) {
        e.preventDefault();
        onSelectId(items[index + 1].id);
      } else if (current.media_kind === 'video') return;
      else if (e.key === '+' || e.key === '=') {
        e.preventDefault();
        setScale((s) => Math.min(5, Number((s + 0.25).toFixed(2))));
      } else if (e.key === '-') {
        e.preventDefault();
        setScale((s) => {
          const next = Math.max(1, Number((s - 0.25).toFixed(2)));
          if (next === 1) setOffset({ x: 0, y: 0 });
          return next;
        });
      } else if (e.key === '0') {
        e.preventDefault();
        setScale(1);
        setOffset({ x: 0, y: 0 });
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [current, hasPrev, hasNext, index, items, onSelectId]);

  const isAdmin = !!me.data?.user.is_admin;
  const isOwner = !!current && current.user_id === me.data?.user.id;

  useEffect(() => {
    if (index < 0) return;
    const preload = () => {
      for (const neighbor of [items[index - 1], items[index + 1]]) {
        if (
          !neighbor || neighbor.media_kind === 'video' ||
          neighbor.deleted_at ||
          (!isAdmin && ['blocked', 'review'].includes(neighbor.moderation_status))
        )
          continue;
        const image = new Image();
        image.fetchPriority = 'low';
        image.src = neighbor.url;
      }
    };
    if (typeof window.requestIdleCallback === 'function') {
      const handle = window.requestIdleCallback(preload);
      return () => window.cancelIdleCallback(handle);
    }
    const timer = window.setTimeout(preload, 200);
    return () => window.clearTimeout(timer);
  }, [index, items, isAdmin]);

  const restrictedForViewer =
    current &&
    (!!current.deleted_at ||
      (['blocked', 'review'].includes(current.moderation_status) &&
        !me.data?.user.is_admin));

  function adjustZoom(delta: number) {
    setScale((prev) => {
      const next = Math.min(5, Math.max(1, Number((prev + delta).toFixed(2))));
      if (next === 1) setOffset({ x: 0, y: 0 });
      return next;
    });
  }

  async function handleRotate(direction: 'cw' | 'ccw') {
    if (!current || rotating) return;
    setRotating(true);
    try {
      const updated = await api<Picture>(`/images/${current.id}/rotate`, 'POST', {
        direction,
      });
      setRevisions((prev) => ({ ...prev, [current.id]: (prev[current.id] || 0) + 1 }));
      setScale(1);
      setOffset({ x: 0, y: 0 });
      onUpdated?.(updated);
      await invalidateImageQueries(client);
      toast.success(direction === 'cw' ? '已顺时针旋转 90°' : '已逆时针旋转 90°');
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      setRotating(false);
    }
  }

  const currentRevision = current ? revisions[current.id] || 0 : 0;

  return (
    <Dialog
      open={!!current}
      onOpenChange={(open) => {
        if (!open) onSelectId(null);
      }}
    >
      <DialogContent
        showCloseButton={false}
        className="max-w-[96vw] sm:max-w-[93vw] h-[92dvh] p-0 gap-0 bg-zinc-950/95 text-zinc-100 border-zinc-800 flex flex-col overflow-hidden"
      >
        <DialogTitle className="sr-only">
          {current?.original_name || '图片预览'}
        </DialogTitle>

        {current && (
          <>
            {/* Top Bar */}
            <div className="flex items-center justify-between gap-2 px-3 sm:px-5 h-14 border-b border-zinc-800/80 shrink-0 min-w-0">
              <div className="flex items-center gap-2 min-w-0">
                <span className="text-xs text-zinc-400 tabular-nums shrink-0">
                  {index + 1} / {items.length}
                </span>
                <span className="font-medium text-sm truncate text-white">
                  {current.original_name}
                </span>
                <span className="hidden md:inline text-xs text-zinc-400 tabular-nums shrink-0">
                  {current.width} × {current.height} · {size(current.size_bytes)}
                </span>
                <Badge
                  size="sm"
                  variant={current.is_public ? 'success' : 'secondary'}
                  appearance="light"
                  className="hidden sm:inline-flex shrink-0"
                >
                  {current.is_public ? '公开' : '私有'}
                </Badge>
                {current.moderation_status &&
                  current.moderation_status !== 'unreviewed' && (
                    <Badge
                      size="sm"
                      variant={reviewBadgeVariant(current.moderation_status)}
                      appearance="light"
                      className="hidden lg:inline-flex shrink-0"
                    >
                      {REVIEW_LABELS[current.moderation_status] ||
                        current.moderation_status}
                    </Badge>
                  )}
              </div>

              <div className="flex items-center gap-1 shrink-0">
                {canUseAiReference(current, me.data?.user.id) && (
                  <Button
                    asChild
                    size="sm"
                    variant="ghost"
                    className="text-zinc-200 hover:bg-zinc-800 hover:text-white"
                  >
                    <Link
                      to={`/app/ai?ref=${current.id}`}
                      aria-label="AI 微调"
                      onClick={() => onSelectId(null)}
                    >
                      <Sparkles />
                      <span className="hidden sm:inline">AI 微调</span>
                    </Link>
                  </Button>
                )}
                {!sharingProblem(current) ? (
                  <>
                    <Button
                      size="sm"
                      variant="ghost"
                      aria-label="复制直链"
                      className="text-zinc-200 hover:bg-zinc-800 hover:text-white"
                      onClick={() =>
                        void copyTextToClipboard(current.url, '直链已复制')
                      }
                    >
                      <Copy />
                      <span className="hidden sm:inline">直链</span>
                    </Button>
                    <Button
                      size="sm"
                      variant="ghost"
                      className="text-zinc-200 hover:bg-zinc-800 hover:text-white hidden lg:inline-flex"
                      onClick={() =>
                        void copyTextToClipboard(
                          imageLink(current, 'markdown'),
                          'Markdown 已复制',
                        )
                      }
                    >
                      <Copy />
                      Markdown
                    </Button>
                  </>
                ) : (
                  onOpenLinks && (
                    <Button
                      size="sm"
                      variant="ghost"
                      className="text-zinc-200 hover:bg-zinc-800 hover:text-white"
                      onClick={() => {
                        onSelectId(null);
                        onOpenLinks(current);
                      }}
                    >
                      <Copy />
                      <span className="hidden sm:inline">分享设置</span>
                    </Button>
                  )
                )}

                {onInspect && (
                  <Button
                    size="sm"
                    variant="ghost"
                    aria-label="查看详情"
                    className="text-zinc-200 hover:bg-zinc-800 hover:text-white"
                    onClick={() => {
                      onSelectId(null);
                      onInspect(current);
                    }}
                  >
                    <Info />
                    <span className="hidden sm:inline">详情</span>
                  </Button>
                )}

                {!restrictedForViewer && (
                  <Button
                    size="sm"
                    mode="icon"
                    variant="ghost"
                    asChild
                    className="text-zinc-200 hover:bg-zinc-800 hover:text-white"
                  >
                    <a
                      href={current.url}
                      target="_blank"
                      rel="noreferrer"
                      aria-label="新窗口查看原图"
                      title="新窗口打开原图"
                    >
                      <ExternalLink />
                    </a>
                  </Button>
                )}

                <Button
                  size="sm"
                  mode="icon"
                  variant="ghost"
                  aria-label="关闭预览"
                  className="text-zinc-200 hover:bg-zinc-800 hover:text-white"
                  onClick={() => onSelectId(null)}
                >
                  <X />
                </Button>
              </div>
            </div>

            {/* Interactive Zoom/Pan Canvas */}
            <div
              onWheel={(e) => {
                if (video || restrictedForViewer) return;
                e.preventDefault();
                adjustZoom(e.deltaY < 0 ? 0.25 : -0.25);
              }}
              onDoubleClick={() => {
                if (video || restrictedForViewer) return;
                if (scale > 1) {
                  setScale(1);
                  setOffset({ x: 0, y: 0 });
                } else {
                  setScale(2.2);
                }
              }}
              onPointerDown={(e) => {
                if (video || scale <= 1 || restrictedForViewer) return;
                if ((e.target as HTMLElement).closest('button,a')) return;
                e.currentTarget.setPointerCapture(e.pointerId);
                setDragging(true);
                dragStartRef.current = {
                  x: e.clientX,
                  y: e.clientY,
                  ox: offset.x,
                  oy: offset.y,
                };
              }}
              onPointerMove={(e) => {
                if (!dragging || !dragStartRef.current) return;
                setOffset({
                  x: dragStartRef.current.ox + (e.clientX - dragStartRef.current.x),
                  y: dragStartRef.current.oy + (e.clientY - dragStartRef.current.y),
                });
              }}
              onPointerUp={() => {
                setDragging(false);
                dragStartRef.current = null;
              }}
              onPointerCancel={() => {
                setDragging(false);
                dragStartRef.current = null;
              }}
              className={cn(
                'relative flex-1 flex items-center justify-center p-4 sm:p-8 pb-16 min-h-0 select-none overflow-hidden',
                !video && 'touch-none',
                scale > 1 && (dragging ? 'cursor-grabbing' : 'cursor-grab'),
              )}
            >
              {hasPrev && (
                <Button
                  mode="icon"
                  variant="ghost"
                  aria-label="上一张"
                  onClick={() => onSelectId(items[index - 1].id)}
                  className="absolute start-3 top-1/2 -translate-y-1/2 z-10 size-10 rounded-full bg-zinc-900/80 text-white hover:bg-zinc-800 border border-zinc-700/60"
                >
                  <ChevronLeft className="size-5" />
                </Button>
              )}

              {restrictedForViewer ? (
                <div className="text-center space-y-2 text-zinc-400">
                  <p className="text-sm">
                    {current.deleted_at
                      ? '图片待清理'
                      : current.moderation_reason || '该图片因审核限制暂不可预览'}
                  </p>
                </div>
              ) : video ? (
                <video
                  key={current.id}
                  src={current.url}
                  poster={current.thumbnail_url}
                  controls
                  playsInline
                  onPlay={() => setSlideshow(false)}
                  className="max-h-full max-w-full object-contain"
                />
              ) : (
                <ProgressiveImage
                  key={`${current.id}-${currentRevision}`}
                  picture={current}
                  scale={scale}
                  offset={offset}
                  revision={currentRevision}
                />
              )}

              {hasNext && (
                <Button
                  mode="icon"
                  variant="ghost"
                  aria-label="下一张"
                  onClick={() => onSelectId(items[index + 1].id)}
                  className="absolute end-3 top-1/2 -translate-y-1/2 z-10 size-10 rounded-full bg-zinc-900/80 text-white hover:bg-zinc-800 border border-zinc-700/60"
                >
                  <ChevronRight className="size-5" />
                </Button>
              )}

              {/* Bottom Floating Pro HUD */}
              {!restrictedForViewer && (
                <div className="absolute bottom-3 start-1/2 -translate-x-1/2 z-20 max-w-[calc(100%-1.5rem)] rounded-full border border-zinc-700/70 bg-zinc-900/85 backdrop-blur-md px-2.5 py-1 shadow-lg flex items-center gap-1 overflow-x-auto">
                  {!video && <>
                  <Button
                    size="sm"
                    mode="icon"
                    variant="ghost"
                    aria-label="缩小"
                    disabled={scale <= 1}
                    onClick={() => adjustZoom(-0.25)}
                    className="size-7 rounded-full text-zinc-200 hover:bg-zinc-800 hover:text-white shrink-0"
                  >
                    <ZoomOut className="size-3.5" />
                  </Button>
                  <button
                    type="button"
                    onClick={() => {
                      setScale(1);
                      setOffset({ x: 0, y: 0 });
                    }}
                    title="点击重置为原始比例"
                    className="cursor-pointer px-1.5 text-xs font-medium tabular-nums text-zinc-200 hover:text-white shrink-0"
                  >
                    {Math.round(scale * 100)}%
                  </button>
                  <Button
                    size="sm"
                    mode="icon"
                    variant="ghost"
                    aria-label="放大"
                    disabled={scale >= 5}
                    onClick={() => adjustZoom(0.25)}
                    className="size-7 rounded-full text-zinc-200 hover:bg-zinc-800 hover:text-white shrink-0"
                  >
                    <ZoomIn className="size-3.5" />
                  </Button>

                  </>}
                  {isOwner && (
                    <>
                      {!video && <>
                      <span className="h-4 w-px bg-zinc-700/80 mx-0.5 shrink-0" />
                      <Button
                        size="sm"
                        mode="icon"
                        variant="ghost"
                        aria-label="逆时针旋转"
                        title="逆时针旋转 90°"
                        disabled={rotating}
                        onClick={() => void handleRotate('ccw')}
                        className="size-7 rounded-full text-zinc-200 hover:bg-zinc-800 hover:text-white shrink-0"
                      >
                        <RotateCcw className="size-3.5" />
                      </Button>
                      <Button
                        size="sm"
                        mode="icon"
                        variant="ghost"
                        aria-label="顺时针旋转"
                        title="顺时针旋转 90°"
                        disabled={rotating}
                        onClick={() => void handleRotate('cw')}
                        className="size-7 rounded-full text-zinc-200 hover:bg-zinc-800 hover:text-white shrink-0"
                      >
                        <RotateCw className="size-3.5" />
                      </Button>
                      </>}
                      <Button
                        size="sm"
                        mode="icon"
                        variant="ghost"
                        aria-pressed={!!current.is_favorite}
                        aria-label={current.is_favorite ? '取消收藏' : '收藏'}
                        onClick={async () => {
                          try {
                            const nextFav = !current.is_favorite;
                            await setPictureFavorite(client, [current], nextFav);
                            onUpdated?.({ ...current, is_favorite: nextFav });
                          } catch (err) {
                            toast.error(errorMessage(err));
                          }
                        }}
                        className={cn(
                          'size-7 rounded-full hover:bg-zinc-800 shrink-0',
                          current.is_favorite ? 'text-amber-400' : 'text-zinc-200 hover:text-white',
                        )}
                      >
                        <Star className={cn('size-3.5', current.is_favorite && 'fill-current')} />
                      </Button>
                    </>
                  )}

                  <span className="h-4 w-px bg-zinc-700/80 mx-0.5 shrink-0" />
                  {items.length > 1 && (
                    <Button
                      size="sm"
                      mode="icon"
                      variant="ghost"
                      aria-pressed={slideshow}
                      aria-label={slideshow ? '暂停幻灯片' : '播放幻灯片'}
                      title={slideshow ? '暂停幻灯片轮播' : '播放幻灯片轮播'}
                      onClick={() => setSlideshow((v) => !v)}
                      className={cn(
                        'size-7 rounded-full hover:bg-zinc-800 shrink-0',
                        slideshow ? 'text-primary bg-primary/15' : 'text-zinc-200 hover:text-white',
                      )}
                    >
                      {slideshow ? <Pause className="size-3.5" /> : <Play className="size-3.5" />}
                    </Button>
                  )}

                  <Button
                    size="sm"
                    mode="icon"
                    variant="ghost"
                    asChild
                    className="size-7 rounded-full text-zinc-200 hover:bg-zinc-800 hover:text-white shrink-0"
                  >
                    <a
                      href={appendCacheVersion(current.url, currentRevision)}
                      download={current.original_name}
                      aria-label={video ? '下载原视频' : '下载原图'}
                      title={video ? '下载原视频到本地' : '下载原图到本地'}
                    >
                      <Download className="size-3.5" />
                    </a>
                  </Button>
                </div>
              )}
            </div>
          </>
        )}
      </DialogContent>
    </Dialog>
  );
}
