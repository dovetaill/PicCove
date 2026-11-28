import { useEffect, useMemo, useState, type FormEvent } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import {
  Calendar,
  ChevronRight,
  Folder,
  FolderHeart,
  FolderPlus,
  FolderTree,
  MapPin,
  MoreHorizontal,
  Pencil,
  RefreshCw,
  Sparkles,
  Trash2,
} from 'lucide-react';
import { Link, useNavigate, useSearchParams } from 'react-router-dom';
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
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select';
import { Skeleton } from '@/components/ui/skeleton';
import { Textarea } from '@/components/ui/textarea';
import {
  buildAlbumTreeOptions,
  getAlbumBreadcrumbs,
  getAlbumChildren,
  getMaxSubtreeDepth,
} from '@/lib/albums-tree';
import {
  AI_CATEGORY_LABELS,
  api,
  errorMessage,
  useMe,
  type Album,
  type SmartAlbumsSummary,
  type TimelineDayBucket,
} from '@/lib/api';
import { cn } from '@/lib/utils';

export function AlbumDialog({
  open,
  album,
  defaultParentId = null,
  allAlbums = [],
  onClose,
  onSaved,
}: {
  open: boolean;
  album?: Album;
  defaultParentId?: string | null;
  allAlbums?: Album[];
  onClose: () => void;
  onSaved: (album: Album) => void;
}) {
  const [busy, setBusy] = useState(false);
  const [parentId, setParentId] = useState<string>('root');
  const client = useQueryClient();

  useEffect(() => {
    if (open) {
      setParentId(album?.parent_id || defaultParentId || 'root');
    }
  }, [open, album, defaultParentId]);

  const subtreeDepth = album ? getMaxSubtreeDepth(allAlbums, album.id) : 1;
  const maxParentDepth = Math.max(0, 5 - subtreeDepth);
  const parentOptions = useMemo(
    () =>
      maxParentDepth > 0
        ? buildAlbumTreeOptions(allAlbums, album?.id, maxParentDepth)
        : [],
    [allAlbums, album?.id, maxParentDepth],
  );

  async function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy) return;
    const values = new FormData(event.currentTarget);
    const resolvedParent = parentId === 'root' ? null : parentId;
    const payload: Record<string, unknown> = {
      name: values.get('name'),
      description: values.get('description'),
    };
    if (album) {
      if ((album.parent_id ?? null) !== resolvedParent) {
        payload.parent_id = resolvedParent;
      }
    } else if (resolvedParent) {
      payload.parent_id = resolvedParent;
    }

    setBusy(true);
    try {
      const saved = await api<Album>(
        album ? `/albums/${album.id}` : '/albums',
        album ? 'PATCH' : 'POST',
        payload,
      );
      await client.invalidateQueries({ queryKey: ['albums'] });
      toast.success(album ? '相册已更新' : '相册已创建');
      onClose();
      onSaved(saved);
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      setBusy(false);
    }
  }

  if (!open) {
    return null;
  }

  return (
    <Dialog
      open
      onOpenChange={(value) => {
        if (!value && !busy) onClose();
      }}
    >
      <DialogContent
        className="sm:max-w-[460px] max-h-[calc(100dvh-2rem)] overflow-y-auto"
        onEscapeKeyDown={(e) => {
          if (busy) e.preventDefault();
        }}
        onPointerDownOutside={(e) => {
          if (busy) e.preventDefault();
        }}
      >
        <DialogHeader>
          <DialogTitle>
            {album
              ? '编辑相册'
              : defaultParentId
                ? '创建子相册'
                : '创建相册'}
          </DialogTitle>
          <DialogDescription>
            {album
              ? '更新相册名称、简介或所在层级目录'
              : '创建相册或子相册（最多支持 5 层文件夹嵌套）'}
          </DialogDescription>
        </DialogHeader>

        <form onSubmit={(e) => void handleSubmit(e)} className="space-y-4">
          <div className="space-y-2">
            <Label htmlFor="album-name-input">名称</Label>
            <Input
              id="album-name-input"
              name="name"
              required
              maxLength={100}
              defaultValue={album?.name || ''}
              placeholder="例如：旅行摄影、博客配图、产品设计"
              disabled={busy}
            />
          </div>

          {allAlbums.length > 0 && (
            <div className="space-y-2">
              <Label>上级相册（文件夹层级）</Label>
              <Select
                value={parentId}
                onValueChange={setParentId}
                disabled={busy}
              >
                <SelectTrigger aria-label="上级相册">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="root">顶层根目录（无上级）</SelectItem>
                  {parentOptions.map(({ album: item, pathLabel }) => (
                    <SelectItem key={item.id} value={item.id}>
                      {pathLabel}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>
          )}

          <div className="space-y-2">
            <Label htmlFor="album-desc-input">描述（选填）</Label>
            <Textarea
              id="album-desc-input"
              name="description"
              maxLength={500}
              rows={3}
              defaultValue={album?.description || ''}
              placeholder="简要记录相册用途…"
              disabled={busy}
            />
          </div>

          <DialogFooter className="gap-2">
            <Button
              type="button"
              variant="outline"
              disabled={busy}
              onClick={onClose}
            >
              取消
            </Button>
            <Button type="submit" disabled={busy}>
              {busy ? '保存中…' : album ? '保存' : '创建相册'}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

function DateArchiveTab({ ownerId }: { ownerId: string }) {
  const [selectedYear, setSelectedYear] = useState<string | null>(null);
  const [selectedMonth, setSelectedMonth] = useState<string | null>(null);

  const tzOffsetMinutes = -new Date().getTimezoneOffset();
  const bucketsQuery = useQuery({
    queryKey: ['timeline-buckets', ownerId, tzOffsetMinutes],
    queryFn: () =>
      api<{ days: TimelineDayBucket[] }>(
        `/images/timeline-buckets?tz_offset_minutes=${tzOffsetMinutes}`,
      ),
  });

  const days = bucketsQuery.data?.days || [];

  const years = useMemo(() => {
    const map = new Map<
      string,
      { year: string; count: number; cover_id: string | null; months: Set<string> }
    >();
    for (const d of days) {
      const y = d.date.slice(0, 4);
      const m = d.date.slice(0, 7);
      const cur = map.get(y);
      if (!cur) {
        map.set(y, {
          year: y,
          count: d.count,
          cover_id: d.cover_id,
          months: new Set([m]),
        });
      } else {
        cur.count += d.count;
        if (!cur.cover_id && d.cover_id) cur.cover_id = d.cover_id;
        cur.months.add(m);
      }
    }
    return Array.from(map.values()).sort((a, b) => b.year.localeCompare(a.year));
  }, [days]);

  const monthsInYear = useMemo(() => {
    if (!selectedYear) return [];
    const map = new Map<
      string,
      { month: string; label: string; count: number; cover_id: string | null; daysCount: number }
    >();
    for (const d of days) {
      if (!d.date.startsWith(`${selectedYear}-`)) continue;
      const ym = d.date.slice(0, 7);
      const cur = map.get(ym);
      if (!cur) {
        map.set(ym, {
          month: ym,
          label: `${Number(d.date.slice(5, 7))} 月`,
          count: d.count,
          cover_id: d.cover_id,
          daysCount: 1,
        });
      } else {
        cur.count += d.count;
        if (!cur.cover_id && d.cover_id) cur.cover_id = d.cover_id;
        cur.daysCount += 1;
      }
    }
    return Array.from(map.values()).sort((a, b) => b.month.localeCompare(a.month));
  }, [days, selectedYear]);

  const daysInMonth = useMemo(() => {
    if (!selectedMonth) return [];
    return days.filter((d) => d.date.startsWith(`${selectedMonth}-`));
  }, [days, selectedMonth]);

  if (bucketsQuery.isPending) {
    return (
      <div className="grid grid-cols-2 sm:grid-cols-3 xl:grid-cols-4 gap-4">
        {Array.from({ length: 4 }).map((_, i) => (
          <Card key={i} className="overflow-hidden">
            <Skeleton className="aspect-[16/10] w-full rounded-none" />
            <CardContent className="p-4 space-y-2">
              <Skeleton className="h-5 w-1/2" />
              <Skeleton className="h-3.5 w-1/3" />
            </CardContent>
          </Card>
        ))}
      </div>
    );
  }

  if (bucketsQuery.isError) {
    return (
      <Card>
        <CardContent className="py-12 text-center space-y-3" role="alert">
          <p className="text-sm text-destructive">
            {errorMessage(bucketsQuery.error)}
          </p>
          <Button variant="outline" onClick={() => void bucketsQuery.refetch()}>
            重试
          </Button>
        </CardContent>
      </Card>
    );
  }

  if (days.length === 0) {
    return (
      <Card>
        <CardContent className="py-16 text-center text-sm text-muted-foreground">
          图库暂无图片记录，上传后将自动按「年 / 月 / 日」生成虚拟归档目录。
        </CardContent>
      </Card>
    );
  }

  return (
    <div className="space-y-4">
      {/* Breadcrumb Drill-down: All Years -> Year -> Month */}
      <nav
        aria-label="日期归档层级"
        className="flex flex-wrap items-center gap-1.5 text-sm rounded-xl border border-border bg-card px-4 py-2.5"
      >
        <button
          type="button"
          onClick={() => {
            setSelectedYear(null);
            setSelectedMonth(null);
          }}
          className={cn(
            'cursor-pointer inline-flex items-center gap-1.5 transition-colors',
            !selectedYear
              ? 'font-semibold text-mono'
              : 'text-muted-foreground hover:text-foreground',
          )}
        >
          <Calendar className="size-4 text-primary" />
          全部年份
        </button>

        {selectedYear && (
          <>
            <ChevronRight className="size-3.5 text-muted-foreground/60" />
            <button
              type="button"
              onClick={() => setSelectedMonth(null)}
              className={cn(
                'cursor-pointer transition-colors',
                !selectedMonth
                  ? 'font-semibold text-mono'
                  : 'text-muted-foreground hover:text-foreground',
              )}
            >
              {selectedYear} 年
            </button>
          </>
        )}

        {selectedMonth && (
          <>
            <ChevronRight className="size-3.5 text-muted-foreground/60" />
            <span className="font-semibold text-mono">
              {Number(selectedMonth.slice(5, 7))} 月
            </span>
          </>
        )}
      </nav>

      {/* Level 1: Years */}
      {!selectedYear && (
        <div className="grid grid-cols-1 sm:grid-cols-2 md:grid-cols-3 xl:grid-cols-4 gap-5">
          {years.map((y) => (
            <Card
              key={y.year}
              onClick={() => setSelectedYear(y.year)}
              className="cursor-pointer group overflow-hidden hover:border-primary/50 transition-colors"
            >
              <div className="relative aspect-[16/10] bg-muted/70 flex items-center justify-center overflow-hidden border-b border-border">
                {y.cover_id ? (
                  <img
                    src={`/api/v1/images/${y.cover_id}/thumbnail`}
                    alt=""
                    loading="lazy"
                    className="h-full w-full object-cover transition-transform duration-300 group-hover:scale-105"
                  />
                ) : (
                  <Folder className="size-10 text-muted-foreground/45" />
                )}
                <Badge
                  variant="secondary"
                  size="sm"
                  className="absolute bottom-2.5 end-2.5 bg-background/85 backdrop-blur-xs"
                >
                  {y.count} 张
                </Badge>
              </div>
              <CardContent className="p-4">
                <h3 className="text-base font-semibold text-mono tabular-nums">
                  {y.year} 年
                </h3>
                <p className="text-xs text-muted-foreground mt-0.5">
                  包含 {y.months.size} 个月份归档
                </p>
              </CardContent>
            </Card>
          ))}
        </div>
      )}

      {/* Level 2: Months */}
      {selectedYear && !selectedMonth && (
        <div className="grid grid-cols-1 sm:grid-cols-2 md:grid-cols-3 xl:grid-cols-4 gap-5">
          {monthsInYear.map((m) => (
            <Card
              key={m.month}
              onClick={() => setSelectedMonth(m.month)}
              className="cursor-pointer group overflow-hidden hover:border-primary/50 transition-colors"
            >
              <div className="relative aspect-[16/10] bg-muted/70 flex items-center justify-center overflow-hidden border-b border-border">
                {m.cover_id ? (
                  <img
                    src={`/api/v1/images/${m.cover_id}/thumbnail`}
                    alt=""
                    loading="lazy"
                    className="h-full w-full object-cover transition-transform duration-300 group-hover:scale-105"
                  />
                ) : (
                  <Folder className="size-10 text-muted-foreground/45" />
                )}
                <Badge
                  variant="secondary"
                  size="sm"
                  className="absolute bottom-2.5 end-2.5 bg-background/85 backdrop-blur-xs"
                >
                  {m.count} 张
                </Badge>
              </div>
              <CardContent className="p-4">
                <h3 className="text-base font-semibold text-mono tabular-nums">
                  {selectedYear} 年 {m.label}
                </h3>
                <p className="text-xs text-muted-foreground mt-0.5">
                  共 {m.daysCount} 个活跃日期目录
                </p>
              </CardContent>
            </Card>
          ))}
        </div>
      )}

      {/* Level 3: Days -> Opens Gallery filtered to exact date */}
      {selectedMonth && (
        <div className="grid grid-cols-1 sm:grid-cols-2 md:grid-cols-3 xl:grid-cols-4 gap-5">
          {daysInMonth.map((d) => (
            <Card
              key={d.date}
              className="group overflow-hidden hover:border-primary/50 transition-colors"
            >
              <Link
                to={`/app?date=${d.date}`}
                className="relative aspect-[16/10] bg-muted/70 flex items-center justify-center overflow-hidden border-b border-border"
              >
                {d.cover_id ? (
                  <img
                    src={`/api/v1/images/${d.cover_id}/thumbnail`}
                    alt=""
                    loading="lazy"
                    className="h-full w-full object-cover transition-transform duration-300 group-hover:scale-105"
                  />
                ) : (
                  <Calendar className="size-10 text-muted-foreground/45" />
                )}
                <Badge
                  variant="secondary"
                  size="sm"
                  className="absolute bottom-2.5 end-2.5 bg-background/85 backdrop-blur-xs"
                >
                  {d.count} 张
                </Badge>
              </Link>
              <CardContent className="p-4">
                <h3 className="text-base font-semibold text-mono tabular-nums">
                  <Link
                    to={`/app?date=${d.date}`}
                    className="hover:text-primary transition-colors"
                  >
                    {d.date}
                  </Link>
                </h3>
                <p className="text-xs text-muted-foreground mt-0.5">
                  点击查看或批量复制当日图片
                </p>
              </CardContent>
            </Card>
          ))}
        </div>
      )}
    </div>
  );
}

function SmartAlbumsTab({ ownerId }: { ownerId: string }) {
  const client = useQueryClient();
  const [backfilling, setBackfilling] = useState(false);

  const smart = useQuery({
    queryKey: ['smart-albums', ownerId],
    queryFn: () => api<SmartAlbumsSummary>('/albums/smart'),
    refetchInterval: (q) =>
      (q.state.data?.pending_count || 0) > 0 ? 4000 : false,
  });

  async function triggerBackfill() {
    if (backfilling) return;
    setBackfilling(true);
    try {
      const res = await api<{ queued: number }>(
        '/ai/classifications/backfill',
        'POST',
        {},
      );
      await client.invalidateQueries({ queryKey: ['smart-albums'] });
      toast.success(
        res.queued > 0
          ? `已将 ${res.queued} 张历史图片加入智能分类队列`
          : '所有图片均已包含智能分类',
      );
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      setBackfilling(false);
    }
  }

  if (smart.isPending) {
    return (
      <div className="grid grid-cols-2 sm:grid-cols-3 xl:grid-cols-4 gap-4">
        {Array.from({ length: 4 }).map((_, i) => (
          <Card key={i} className="overflow-hidden">
            <Skeleton className="aspect-[16/10] w-full rounded-none" />
            <CardContent className="p-4 space-y-2">
              <Skeleton className="h-5 w-1/2" />
              <Skeleton className="h-3.5 w-1/3" />
            </CardContent>
          </Card>
        ))}
      </div>
    );
  }

  if (smart.isError) {
    return (
      <Card>
        <CardContent className="py-12 text-center space-y-3" role="alert">
          <p className="text-sm text-destructive">{errorMessage(smart.error)}</p>
          <Button variant="outline" onClick={() => void smart.refetch()}>
            重试
          </Button>
        </CardContent>
      </Card>
    );
  }

  const data = smart.data;
  const hasAny = data.categories.length > 0 || data.locations.length > 0;

  return (
    <div className="space-y-6">
      {/* Status & Backfill Bar */}
      <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-border bg-card px-4 py-3">
        <div className="flex items-center gap-2.5 text-xs text-muted-foreground">
          <Sparkles className="size-4 text-primary shrink-0" />
          <span>
            {data.pending_count > 0
              ? `AI 正在后台自动识别分类中（剩余 ${data.pending_count} 张）…`
              : data.ai_enabled
                ? 'AI 视觉智能分类已启用，新上传图片将自动归入人物、景色、截图等类别并生成检索标签'
                : '可在管理控制台「系统设置 → AI 生图与审核」开启 AI 智能分类（也可在图片详情中手动打标归类）'}
          </span>
        </div>

        {data.ai_enabled && data.unclassified_count > 0 && (
          <Button
            size="sm"
            variant="outline"
            disabled={backfilling}
            onClick={() => void triggerBackfill()}
          >
            <RefreshCw className={backfilling ? 'animate-spin' : undefined} />
            扫描归类存量图片（{data.unclassified_count}）
          </Button>
        )}
      </div>

      {!hasAny ? (
        <Card>
          <CardContent className="py-16 flex flex-col items-center text-center gap-2">
            <Sparkles className="size-8 text-muted-foreground/50" />
            <h3 className="text-base font-semibold text-mono">暂无智能分类聚合</h3>
            <p className="text-xs text-muted-foreground max-w-md">
              开启 AI 智能分类并扫描图片，或在图片详情中标注类别后，此处会自动聚合人物、景色、截图、美食与拍摄地点相册。
            </p>
          </CardContent>
        </Card>
      ) : (
        <>
          {data.categories.length > 0 && (
            <div className="space-y-3">
              <h3 className="text-sm font-semibold text-mono flex items-center gap-1.5">
                <Sparkles className="size-4 text-primary" />
                场景与内容智能相册
              </h3>
              <div className="grid grid-cols-1 sm:grid-cols-2 md:grid-cols-3 xl:grid-cols-4 gap-5">
                {data.categories.map((cat) => {
                  const title = AI_CATEGORY_LABELS[cat.category] || cat.category;
                  return (
                    <Card
                      key={cat.category}
                      className="group overflow-hidden hover:border-primary/50 transition-colors"
                    >
                      <Link
                        to={`/app?ai_category=${encodeURIComponent(cat.category)}`}
                        className="relative aspect-[16/10] bg-muted/70 flex items-center justify-center overflow-hidden border-b border-border"
                      >
                        {cat.cover_id ? (
                          <img
                            src={`/api/v1/images/${cat.cover_id}/thumbnail`}
                            alt=""
                            loading="lazy"
                            className="h-full w-full object-cover transition-transform duration-300 group-hover:scale-105"
                          />
                        ) : (
                          <Sparkles className="size-9 text-muted-foreground/45" />
                        )}
                        <Badge
                          variant="secondary"
                          size="sm"
                          className="absolute bottom-2.5 end-2.5 bg-background/85 backdrop-blur-xs"
                        >
                          {cat.count} 张
                        </Badge>
                      </Link>
                      <CardContent className="p-4">
                        <h4 className="text-base font-semibold text-mono">
                          <Link
                            to={`/app?ai_category=${encodeURIComponent(cat.category)}`}
                            className="hover:text-primary transition-colors"
                          >
                            {title}
                          </Link>
                        </h4>
                      </CardContent>
                    </Card>
                  );
                })}
              </div>
            </div>
          )}

          {data.locations.length > 0 && (
            <div className="space-y-3">
              <h3 className="text-sm font-semibold text-mono flex items-center gap-1.5">
                <MapPin className="size-4 text-primary" />
                拍摄地点足迹
              </h3>
              <div className="grid grid-cols-1 sm:grid-cols-2 md:grid-cols-3 xl:grid-cols-4 gap-5">
                {data.locations.map((loc) => (
                  <Card
                    key={loc.location}
                    className="group overflow-hidden hover:border-primary/50 transition-colors"
                  >
                    <Link
                      to={`/app?location=${encodeURIComponent(loc.location)}`}
                      className="relative aspect-[16/10] bg-muted/70 flex items-center justify-center overflow-hidden border-b border-border"
                    >
                      {loc.cover_id ? (
                        <img
                          src={`/api/v1/images/${loc.cover_id}/thumbnail`}
                          alt=""
                          loading="lazy"
                          className="h-full w-full object-cover transition-transform duration-300 group-hover:scale-105"
                        />
                      ) : (
                        <MapPin className="size-9 text-muted-foreground/45" />
                      )}
                      <Badge
                        variant="secondary"
                        size="sm"
                        className="absolute bottom-2.5 end-2.5 bg-background/85 backdrop-blur-xs"
                      >
                        {loc.count} 张
                      </Badge>
                    </Link>
                    <CardContent className="p-4">
                      <h4 className="text-base font-semibold text-mono">
                        <Link
                          to={`/app?location=${encodeURIComponent(loc.location)}`}
                          className="hover:text-primary transition-colors"
                        >
                          {loc.location}
                        </Link>
                      </h4>
                    </CardContent>
                  </Card>
                ))}
              </div>
            </div>
          )}
        </>
      )}
    </div>
  );
}

export function AlbumsPage() {
  const navigate = useNavigate();
  const [searchParams, setSearchParams] = useSearchParams();
  const activeTab = (searchParams.get('tab') || 'custom') as
    | 'custom'
    | 'smart'
    | 'dates';
  const currentParentId = searchParams.get('parent') || null;

  const client = useQueryClient();
  const [creating, setCreating] = useState(false);
  const [createParentId, setCreateParentId] = useState<string | null>(null);
  const [editing, setEditing] = useState<Album | null>(null);
  const [deleting, setDeleting] = useState<Album | null>(null);
  const [busyDelete, setBusyDelete] = useState(false);

  const me = useMe();
  const ownerId = me.data?.user.id || '';
  const albums = useQuery({
    queryKey: ['albums', ownerId],
    queryFn: () => api<Album[]>('/albums'),
  });

  const allAlbums = albums.data || [];
  const breadcrumbs = useMemo(
    () => getAlbumBreadcrumbs(allAlbums, currentParentId),
    [allAlbums, currentParentId],
  );
  const visibleCustomAlbums = useMemo(
    () => getAlbumChildren(allAlbums, currentParentId),
    [allAlbums, currentParentId],
  );
  const childCountById = useMemo(() => {
    const counts = new Map<string, number>();
    for (const item of allAlbums) {
      if (item.parent_id) {
        counts.set(item.parent_id, (counts.get(item.parent_id) || 0) + 1);
      }
    }
    return counts;
  }, [allAlbums]);

  function switchTab(next: 'custom' | 'smart' | 'dates') {
    if (next === 'custom') {
      setSearchParams({});
    } else {
      setSearchParams({ tab: next });
    }
  }

  async function confirmDelete() {
    if (!deleting || busyDelete) return;
    setBusyDelete(true);
    try {
      await api(`/albums/${deleting.id}`, 'DELETE');
      await Promise.all([
        client.invalidateQueries({ queryKey: ['albums'] }),
        client.invalidateQueries({ queryKey: ['images'] }),
      ]);
      toast.success('相册已删除（相册内图片与子相册均安全保留）');
      setDeleting(null);
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      setBusyDelete(false);
    }
  }

  return (
    <div className="container space-y-6">
      <Toolbar>
        <ToolbarHeading
          title="我的相册"
          description="将人工多级文件夹、AI 智能分类与按日自动归档清晰分栏管理"
          badge={
            albums.data ? (
              <Badge variant="secondary" appearance="light" size="sm">
                {albums.data.length} 个自定义相册
              </Badge>
            ) : undefined
          }
        />
        <ToolbarActions>
          {activeTab === 'custom' && (
            <Button
              onClick={() => {
                setCreateParentId(currentParentId);
                setCreating(true);
              }}
            >
              <FolderPlus />
              {currentParentId ? '新建子相册' : '创建相册'}
            </Button>
          )}
        </ToolbarActions>
      </Toolbar>

      {/* Clean 3-Tab Switcher separating Custom Folders, AI Smart Albums & Virtual Date Archive */}
      <div
        role="tablist"
        aria-label="相册视图分类"
        className="inline-flex flex-wrap items-center gap-1 rounded-xl border border-border bg-card p-1 shadow-2xs"
      >
        {(
          [
            ['custom', '自定义相册', FolderHeart],
            ['smart', 'AI 智能分类', Sparkles],
            ['dates', '日期归档（年/月/日）', Calendar],
          ] as const
        ).map(([key, label, Icon]) => {
          const active = activeTab === key;
          return (
            <button
              key={key}
              type="button"
              role="tab"
              aria-selected={active}
              onClick={() => switchTab(key)}
              className={cn(
                'cursor-pointer inline-flex items-center gap-2 rounded-lg px-3.5 py-2 text-xs sm:text-sm font-medium transition-colors',
                active
                  ? 'bg-primary/10 text-primary font-semibold'
                  : 'text-muted-foreground hover:text-foreground hover:bg-muted/60',
              )}
            >
              <Icon className="size-4" />
              {label}
            </button>
          );
        })}
      </div>

      {/* Tab 2: AI Smart Classification */}
      {activeTab === 'smart' && <SmartAlbumsTab ownerId={ownerId} />}

      {/* Tab 3: Virtual Year/Month/Day Archive */}
      {activeTab === 'dates' && <DateArchiveTab ownerId={ownerId} />}

      {/* Tab 1: Custom Hierarchical Albums */}
      {activeTab === 'custom' && (
        <div className="space-y-4">
          {currentParentId && (
            <nav
              aria-label="子相册路径"
              className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-border bg-card px-4 py-2.5 text-sm"
            >
              <div className="flex flex-wrap items-center gap-1.5 min-w-0">
                <button
                  type="button"
                  onClick={() => setSearchParams({})}
                  className="cursor-pointer inline-flex items-center gap-1.5 text-muted-foreground hover:text-foreground transition-colors"
                >
                  <FolderTree className="size-4 text-primary" />
                  根目录
                </button>
                {breadcrumbs.map((crumb, idx) => {
                  const isLast = idx === breadcrumbs.length - 1;
                  return (
                    <span key={crumb.id} className="inline-flex items-center gap-1.5">
                      <ChevronRight className="size-3.5 text-muted-foreground/60" />
                      {isLast ? (
                        <span className="font-semibold text-mono">
                          {crumb.name}
                        </span>
                      ) : (
                        <button
                          type="button"
                          onClick={() => setSearchParams({ parent: crumb.id })}
                          className="cursor-pointer text-muted-foreground hover:text-foreground transition-colors"
                        >
                          {crumb.name}
                        </button>
                      )}
                    </span>
                  );
                })}
              </div>

              <Button size="sm" variant="outline" asChild>
                <Link to={`/app?album=${currentParentId}`}>
                  查看本册直属图片
                </Link>
              </Button>
            </nav>
          )}

          {albums.isPending ? (
            <div className="grid grid-cols-1 sm:grid-cols-2 md:grid-cols-3 xl:grid-cols-4 gap-5">
              {Array.from({ length: 4 }).map((_, idx) => (
                <Card key={idx} className="overflow-hidden">
                  <Skeleton className="aspect-[16/10] w-full rounded-none" />
                  <CardContent className="p-4 space-y-2">
                    <Skeleton className="h-5 w-2/3" />
                    <Skeleton className="h-4 w-1/3" />
                  </CardContent>
                </Card>
              ))}
            </div>
          ) : albums.isError ? (
            <Card>
              <CardContent className="py-12 text-center space-y-3" role="alert">
                <p className="text-sm text-destructive">
                  {errorMessage(albums.error)}
                </p>
                <Button variant="outline" onClick={() => void albums.refetch()}>
                  重试
                </Button>
              </CardContent>
            </Card>
          ) : visibleCustomAlbums.length === 0 ? (
            <Card>
              <CardContent className="py-16 flex flex-col items-center text-center gap-3">
                <span className="flex size-12 items-center justify-center rounded-2xl bg-primary/10 text-primary">
                  <FolderHeart className="size-6" />
                </span>
                <div className="space-y-1">
                  <h2 className="text-base font-semibold text-mono">
                    {currentParentId ? '此目录下还没有子相册' : '还没有创建相册'}
                  </h2>
                  <p className="text-sm text-muted-foreground">
                    {currentParentId
                      ? '可在此创建子相册做多层归类，或直接查看本相册中的图片'
                      : '创建第一个主题相册，支持像文件夹一样嵌套子相册'}
                  </p>
                </div>
                <div className="flex items-center gap-2 mt-2">
                  <Button
                    onClick={() => {
                      setCreateParentId(currentParentId);
                      setCreating(true);
                    }}
                  >
                    <FolderPlus />
                    {currentParentId ? '新建子相册' : '创建相册'}
                  </Button>
                  {currentParentId && (
                    <Button variant="outline" asChild>
                      <Link to={`/app?album=${currentParentId}`}>
                        查看本册图片
                      </Link>
                    </Button>
                  )}
                </div>
              </CardContent>
            </Card>
          ) : (
            <div className="grid grid-cols-1 sm:grid-cols-2 md:grid-cols-3 xl:grid-cols-4 gap-5">
              {visibleCustomAlbums.map((album) => {
                const subCount = childCountById.get(album.id) || 0;
                return (
                  <Card
                    key={album.id}
                    className="group overflow-hidden hover:border-primary/40 transition-colors"
                  >
                    <Link
                      to={`/app?album=${album.id}`}
                      aria-label={`打开相册 ${album.name}`}
                      className="relative aspect-[16/10] bg-muted/70 flex items-center justify-center overflow-hidden border-b border-border"
                    >
                      {album.cover_id ? (
                        <img
                          src={`/api/v1/images/${album.cover_id}/thumbnail`}
                          alt=""
                          loading="lazy"
                          className="h-full w-full object-cover transition-transform duration-300 group-hover:scale-105"
                        />
                      ) : (
                        <FolderHeart className="size-10 text-muted-foreground/45" />
                      )}
                      <div className="absolute bottom-2.5 end-2.5 flex items-center gap-1.5">
                        {subCount > 0 && (
                          <Badge
                            variant="primary"
                            size="sm"
                            className="bg-primary/90 text-primary-foreground shadow-2xs"
                          >
                            {subCount} 子相册
                          </Badge>
                        )}
                        {album.image_count !== undefined && (
                          <Badge
                            variant="secondary"
                            size="sm"
                            className="bg-background/85 backdrop-blur-xs shadow-2xs"
                          >
                            {album.image_count} 张
                          </Badge>
                        )}
                      </div>
                    </Link>

                    <CardContent className="p-4 space-y-2.5">
                      <div className="flex items-start justify-between gap-2">
                        <div className="min-w-0 space-y-1">
                          <h2 className="text-base font-semibold text-mono truncate">
                            <Link
                              to={`/app?album=${album.id}`}
                              className="hover:text-primary transition-colors"
                            >
                              {album.name}
                            </Link>
                          </h2>
                          <p className="text-xs text-muted-foreground line-clamp-2 min-h-[1rem]">
                            {album.description || '点击查看与管理相册图片'}
                          </p>
                        </div>

                        <DropdownMenu>
                          <DropdownMenuTrigger asChild>
                            <Button
                              size="sm"
                              mode="icon"
                              variant="ghost"
                              aria-label={`相册操作 ${album.name}`}
                              className="size-8 shrink-0"
                            >
                              <MoreHorizontal />
                            </Button>
                          </DropdownMenuTrigger>
                          <DropdownMenuContent align="end">
                            <DropdownMenuItem
                              onSelect={() =>
                                setSearchParams({ parent: album.id })
                              }
                            >
                              <FolderTree />
                              进入子相册目录（{subCount}）
                            </DropdownMenuItem>
                            <DropdownMenuItem
                              onSelect={() => {
                                setCreateParentId(album.id);
                                setCreating(true);
                              }}
                            >
                              <FolderPlus />
                              新建子相册
                            </DropdownMenuItem>
                            <DropdownMenuItem
                              aria-label={`编辑相册 ${album.name}`}
                              onSelect={() => setEditing(album)}
                            >
                              <Pencil />
                              编辑相册
                            </DropdownMenuItem>
                            <DropdownMenuSeparator />
                            <DropdownMenuItem
                              variant="destructive"
                              aria-label={`删除相册 ${album.name}`}
                              onSelect={() => setDeleting(album)}
                            >
                              <Trash2 />
                              删除相册
                            </DropdownMenuItem>
                          </DropdownMenuContent>
                        </DropdownMenu>
                      </div>

                      {subCount > 0 && (
                        <Button
                          type="button"
                          size="sm"
                          variant="outline"
                          className="w-full h-7 text-xs"
                          onClick={() => setSearchParams({ parent: album.id })}
                        >
                          <FolderTree className="size-3.5" />
                          展开 {subCount} 个子相册
                        </Button>
                      )}
                    </CardContent>
                  </Card>
                );
              })}
            </div>
          )}
        </div>
      )}

      <AlbumDialog
        open={creating || !!editing}
        album={editing || undefined}
        defaultParentId={createParentId}
        allAlbums={allAlbums}
        onClose={() => {
          setCreating(false);
          setCreateParentId(null);
          setEditing(null);
        }}
        onSaved={(saved) => {
          if (creating && !createParentId) {
            navigate(`/app?album=${saved.id}`);
          }
        }}
      />

      <AlertDialog
        open={!!deleting}
        onOpenChange={(open) => {
          if (!open && !busyDelete) setDeleting(null);
        }}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>删除相册「{deleting?.name}」？</AlertDialogTitle>
            <AlertDialogDescription>
              删除相册不会删除其中的图片或下级子相册，所有图片外链均保持有效。
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel disabled={busyDelete}>取消</AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              disabled={busyDelete}
              onClick={(e) => {
                e.preventDefault();
                void confirmDelete();
              }}
            >
              {busyDelete ? '正在删除…' : '确认删除相册'}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}
