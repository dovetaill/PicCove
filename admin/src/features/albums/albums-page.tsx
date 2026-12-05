import { useEffect, useMemo, useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import {
  Calendar,
  ChevronDown,
  ChevronRight,
  Download,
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
  Users,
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
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Skeleton } from '@/components/ui/skeleton';
import {
  getAlbumBreadcrumbs,
  getAlbumChildren,
} from '@/lib/albums-tree';
import {
  AI_CATEGORY_LABELS,
  api,
  errorMessage,
  useMe,
  type Album,
  type PersonCluster,
  type PersonMerge,
  type PersonPatch,
  type PlaceBucket,
  type SmartAlbumsSummary,
  type SmartBackfillResult,
  type TimelineDayBucket,
} from '@/lib/api';
import { AlbumShareDialog } from './album-share-dialog';
import { AlbumDialog } from './album-dialog';
import { FaceAvatar, PersonMergeDialog } from './person-merge-dialog';
import { downloadZipArchive } from '@/lib/image-actions';
import { cn } from '@/lib/utils';

const EMPTY_DAYS: TimelineDayBucket[] = [];
const EMPTY_ALBUMS: Album[] = [];

function DateArchiveTab({ ownerId }: { ownerId: string }) {
  const [selectedYear, setSelectedYear] = useState<string | null>(null);
  const [selectedMonth, setSelectedMonth] = useState<string | null>(null);

  const tzOffsetMinutes = -new Date().getTimezoneOffset();
  const bucketsQuery = useQuery({
    queryKey: ['images-timeline', ownerId, tzOffsetMinutes],
    queryFn: () =>
      api<{ days: TimelineDayBucket[] }>(
        `/images/timeline-buckets?tz_offset_minutes=${tzOffsetMinutes}`,
      ),
  });

  const days = bucketsQuery.data?.days ?? EMPTY_DAYS;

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

function SmartBackfillButton({ scope, ownerId, hint }: { scope: 'people' | 'places' | 'exif'; ownerId: string; hint?: string }) {
  const client = useQueryClient();
  const task = useMutation({
    mutationFn: () => api<SmartBackfillResult>('/albums/smart/backfill', 'POST', { scope }),
    onError: (error) => toast.error(errorMessage(error)),
    onSuccess: async ({ queued }) => {
      const label =
        scope === 'people'
          ? '人物扫描'
          : scope === 'places'
            ? '地点补全'
            : '相机 EXIF 提取';
      const message = queued
        ? scope === 'exif'
          ? `已提取并补全 ${queued} 张图片的相机拍摄参数`
          : `已将 ${queued} 张图片加入${label}队列`
        : `没有需要${label}的存量图片`;
      if (hint) toast.info(`${message}。${hint}`);
      else toast.success(message);
      await Promise.all([
        client.invalidateQueries({ queryKey: ['smart-albums', ownerId] }),
        client.invalidateQueries({ queryKey: ['images'] }),
        ...(scope === 'exif'
          ? []
          : [
              client.invalidateQueries({
                queryKey: [scope === 'people' ? 'smart-people' : 'smart-places', ownerId],
              }),
            ]),
      ]);
    },
  });
  return (
    <Button size="sm" variant="outline" disabled={task.isPending} onClick={() => task.mutate()}>
      <RefreshCw className={task.isPending ? 'animate-spin' : undefined} />
      {scope === 'people'
        ? '扫描归类存量人物'
        : scope === 'places'
          ? '补全存量图片详细地点'
          : '提取存量相机 EXIF'}
    </Button>
  );
}

function PeopleAlbums({ ownerId, summary, hint }: { ownerId: string; summary: SmartAlbumsSummary['people_summary']; hint?: string }) {
  const client = useQueryClient();
  const [expanded, setExpanded] = useState(false);
  const [showHidden, setShowHidden] = useState(false);
  const [dialog, setDialog] = useState<{ kind: 'name' | 'merge' | 'hide'; person: PersonCluster } | null>(null);
  const [name, setName] = useState('');
  const people = useQuery({
    queryKey: ['smart-people', ownerId, false],
    queryFn: () => api<PersonCluster[]>('/albums/smart/people'),
  });
  const allPeople = useQuery({
    queryKey: ['smart-people', ownerId, true],
    queryFn: () => api<PersonCluster[]>('/albums/smart/people?include_singletons=true'),
    enabled: expanded && summary.singleton_count > 0,
  });
  const hiddenPeople = useQuery({
    queryKey: ['smart-people-hidden', ownerId],
    queryFn: () => api<PersonCluster[]>('/albums/smart/people?include_singletons=true&include_hidden=true'),
    enabled: showHidden,
  });
  useEffect(() => {
    void client.invalidateQueries({ queryKey: ['smart-people', ownerId] }, { cancelRefetch: false });
  }, [client, ownerId, summary.pending_count]);

  const edit = useMutation({
    mutationFn: ({ id, change }: { id: string; change: PersonPatch | PersonMerge }) =>
      'target_id' in change
        ? api<void>(`/albums/smart/people/${id}/merge`, 'POST', change)
        : api<void>(`/albums/smart/people/${id}`, 'PATCH', change),
    onError: (error) => toast.error(errorMessage(error)),
    onSuccess: async () => {
      setDialog(null);
      toast.success('人物相册已更新');
      await Promise.all([
        client.invalidateQueries({ queryKey: ['smart-albums', ownerId] }),
        client.invalidateQueries({ queryKey: ['smart-people', ownerId] }),
        client.invalidateQueries({ queryKey: ['smart-people-hidden', ownerId] }),
        client.invalidateQueries({ queryKey: ['image-faces', ownerId] }),
        client.invalidateQueries({ queryKey: ['images'] }),
      ]);
    },
  });

  function renderPeople(list: PersonCluster[]) {
    return (
      <div className="grid grid-cols-2 gap-3 sm:grid-cols-3 md:grid-cols-4 xl:grid-cols-6">
        {list.map((person) => {
          const label = person.name || '未命名人物';
          return (
            <Card key={person.id} className="relative hover:border-primary/50">
              <Link to={`/app?person_id=${person.id}&person_name=${encodeURIComponent(label)}`}
                className="flex flex-col items-center gap-1 rounded-xl px-3 pb-4 pt-6 text-center">
                <FaceAvatar faceId={person.cover_face_id} className="mb-1 size-16" />
                <span className={cn('max-w-full truncate text-sm font-medium', !person.name && 'text-muted-foreground')}>{label}</span>
                <span className="text-xs text-muted-foreground">{person.image_count} 张</span>
              </Link>
              <DropdownMenu>
                <DropdownMenuTrigger asChild>
                  <Button variant="ghost" size="sm" mode="icon" className="absolute end-1 top-1" aria-label={`${label}的人物操作`} disabled={edit.isPending}>
                    <MoreHorizontal />
                  </Button>
                </DropdownMenuTrigger>
                <DropdownMenuContent align="end">
                  <DropdownMenuItem onSelect={() => { setName(person.name || ''); setDialog({ kind: 'name', person }); }}>
                    {person.name ? '重命名' : '命名'}
                  </DropdownMenuItem>
                  <DropdownMenuItem onSelect={() => setDialog({ kind: 'merge', person })}>合并到其他人物</DropdownMenuItem>
                  <DropdownMenuItem onSelect={() => setDialog({ kind: 'hide', person })}>隐藏此人物</DropdownMenuItem>
                </DropdownMenuContent>
              </DropdownMenu>
            </Card>
          );
        })}
      </div>
    );
  }

  const hiddenList = (hiddenPeople.data || []).filter((p) => p.hidden);

  return (
    <section className="space-y-3" aria-label="人物相册">
      <div className="flex items-center justify-between gap-2">
        <h3 className="flex items-center gap-2 text-sm font-semibold"><Users className="size-4 text-primary" />人物相册</h3>
        <Button
          type="button"
          size="sm"
          variant="ghost"
          className="h-7 px-2 text-xs text-muted-foreground"
          onClick={() => setShowHidden((v) => !v)}
        >
          {showHidden ? '收起已隐藏人物' : '管理已隐藏人物'}
        </Button>
      </div>
      {summary.pending_count > 0 && <p className="text-xs text-muted-foreground">待扫描 {summary.pending_count} 张</p>}
      {hint && <p className="text-sm text-muted-foreground">{hint}</p>}
      {people.isError ? (
        <p role="alert" className="text-sm text-destructive">{errorMessage(people.error)} <Button size="sm" variant="ghost" onClick={() => void people.refetch()}>重试</Button></p>
      ) : people.isPending ? <Skeleton className="h-24 w-28" /> : people.data.length > 0 ? renderPeople(people.data) : (
        <p className="text-sm text-muted-foreground">{summary.singleton_count ? '已命名或出现在多张照片中的人物会显示在这里。' : '暂无已归类的人物。'}</p>
      )}
      {summary.singleton_count > 0 && (
        <div className="space-y-3">
          <Button variant="outline" className="w-full justify-start" aria-expanded={expanded} aria-controls="singleton-faces"
            onClick={() => setExpanded(!expanded)}>
            <ChevronDown className={cn('transition-transform', expanded && 'rotate-180')} />
            {expanded ? '收起' : '展开更多'}单次出现面孔（{summary.singleton_count}）
          </Button>
          <div id="singleton-faces" hidden={!expanded}>
            {expanded && (allPeople.isError ? (
              <p role="alert" className="text-sm text-destructive">{errorMessage(allPeople.error)} <Button size="sm" variant="ghost" onClick={() => void allPeople.refetch()}>重试</Button></p>
            ) : allPeople.isPending ? <Skeleton className="h-24 w-28" /> : renderPeople(allPeople.data.filter((person) => person.is_singleton)))}
          </div>
        </div>
      )}
      {showHidden && (
        <div className="rounded-xl border border-border bg-muted/30 p-3.5 space-y-2.5">
          <p className="text-xs font-medium text-muted-foreground">已隐藏的人物（恢复后将重新出现在人物相册中）</p>
          {hiddenPeople.isPending ? (
            <Skeleton className="h-12 w-full" />
          ) : hiddenPeople.isError ? (
            <p role="alert" className="text-xs text-destructive">{errorMessage(hiddenPeople.error)}</p>
          ) : hiddenList.length === 0 ? (
            <p className="text-xs text-muted-foreground">当前没有已隐藏的人物。</p>
          ) : (
            <div className="flex flex-wrap gap-2">
              {hiddenList.map((person) => {
                const label = person.name || '未命名人物';
                return (
                  <div
                    key={person.id}
                    className="inline-flex items-center gap-2 rounded-lg border border-border bg-card px-2.5 py-1.5 text-xs"
                  >
                    <FaceAvatar faceId={person.cover_face_id} className="size-7" />
                    <span className="max-w-32 truncate font-medium">{label}</span>
                    <span className="text-muted-foreground">({person.image_count})</span>
                    <Button
                      type="button"
                      size="sm"
                      variant="outline"
                      className="h-6 px-2 text-xs"
                      disabled={edit.isPending}
                      onClick={() => edit.mutate({ id: person.id, change: { hidden: false } })}
                    >
                      恢复显示
                    </Button>
                  </div>
                );
              })}
            </div>
          )}
        </div>
      )}
      {dialog?.kind === 'hide' && (
        <AlertDialog open onOpenChange={(open) => { if (!open && !edit.isPending) setDialog(null); }}>
          <AlertDialogContent>
            <AlertDialogHeader>
              <AlertDialogTitle>隐藏「{dialog.person.name || '未命名人物'}」？</AlertDialogTitle>
              <AlertDialogDescription>
                隐藏后该人物将不在默认人物相册列表中展示，照片本身不会被删除；你随时可以通过右上角「管理已隐藏人物」恢复显示。
              </AlertDialogDescription>
            </AlertDialogHeader>
            <AlertDialogFooter>
              <AlertDialogCancel disabled={edit.isPending}>取消</AlertDialogCancel>
              <AlertDialogAction
                disabled={edit.isPending}
                onClick={(e) => {
                  e.preventDefault();
                  edit.mutate({ id: dialog.person.id, change: { hidden: true } });
                }}
              >
                确认隐藏
              </AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>
      )}
      {dialog?.kind === 'name' && (
        <Dialog open onOpenChange={(open) => { if (!open && !edit.isPending) setDialog(null); }}>
          <DialogContent aria-describedby={undefined}>
            <DialogHeader><DialogTitle>{dialog.person.name ? '重命名人物' : '命名人物'}</DialogTitle></DialogHeader>
            <form onSubmit={(e) => { e.preventDefault(); edit.mutate({ id: dialog.person.id, change: { name: name.trim() } }); }}>
              <Label htmlFor="person-name">人物姓名</Label>
              <Input id="person-name" className="mt-2" value={name} onChange={(e) => setName(e.target.value)} required />
              <DialogFooter>
                <Button type="button" variant="outline" disabled={edit.isPending} onClick={() => setDialog(null)}>取消</Button>
                <Button type="submit" disabled={edit.isPending || !name.trim()}>保存</Button>
              </DialogFooter>
            </form>
          </DialogContent>
        </Dialog>
      )}
      {dialog?.kind === 'merge' && (
        <PersonMergeDialog mode="merge" ownerId={ownerId} excludeIds={[dialog.person.id]} busy={edit.isPending}
          onClose={() => setDialog(null)} onConfirm={(target_id) => edit.mutate({ id: dialog.person.id, change: { target_id } })} />
      )}
    </section>
  );
}

function PlaceAlbums({ ownerId, summary, locations }: {
  ownerId: string;
  summary: SmartAlbumsSummary['places_summary'];
  locations: SmartAlbumsSummary['locations'];
}) {
  const client = useQueryClient();
  const [path, setPath] = useState<string[]>([]);
  const [city, district] = path;
  const children = useQuery({
    queryKey: ['smart-places', ownerId, city, district],
    enabled: !!city,
    queryFn: () => {
      const params = new URLSearchParams({ city });
      if (district) params.set('district', district);
      return api<PlaceBucket[]>(`/albums/smart/places?${params}`);
    },
  });
  useEffect(() => {
    void client.invalidateQueries({ queryKey: ['smart-places', ownerId] }, { cancelRefetch: false });
  }, [client, ownerId, summary.pending_count]);
  const cities = new Set(summary.cities.map((place) => place.name));
  const buckets = city ? children.data ?? [] : [
    ...summary.cities,
    ...locations.filter((loc) => !cities.has(loc.location)).map((loc) => ({
      name: loc.location, place_path: null, count: loc.count, child_count: 0, cover_id: loc.cover_id,
    })),
  ];
  return (
    <section className="space-y-3" aria-label="拍摄地点足迹">
      <h3 className="flex items-center gap-2 text-sm font-semibold"><MapPin className="size-4 text-primary" />拍摄地点足迹</h3>
      {summary.pending_count > 0 && <p className="text-xs text-muted-foreground">待补全 {summary.pending_count} 张</p>}
      <nav aria-label="拍摄地点层级" className="flex flex-wrap items-center gap-1.5 rounded-xl border border-border bg-card px-4 py-2.5 text-sm">
        <button type="button" className={cn('cursor-pointer hover:text-primary', !city && 'font-semibold')} onClick={() => setPath([])}>全部地点</button>
        {city && <>
          <ChevronRight className="size-3.5 text-muted-foreground" />
          <button type="button" className={cn('cursor-pointer hover:text-primary', !district && 'font-semibold')} onClick={() => setPath([city])}>{city}</button>
        </>}
        {district && <><ChevronRight className="size-3.5 text-muted-foreground" /><span className="font-semibold">{district}</span></>}
      </nav>
      {city && children.isError ? (
        <p role="alert" className="text-sm text-destructive">{errorMessage(children.error)} <Button size="sm" variant="ghost" onClick={() => void children.refetch()}>重试</Button></p>
      ) : city && children.isPending ? <Skeleton className="h-28 w-full" /> : buckets.length === 0 ? (
        <p className="text-sm text-muted-foreground">暂无此层级的拍摄地点。</p>
      ) : (
        <div className="grid grid-cols-1 gap-5 sm:grid-cols-2 md:grid-cols-3 xl:grid-cols-4">
          {buckets.map((place) => {
            const canDrill = !district && place.child_count > 0;
            const href = place.place_path === null ? `/app?location=${encodeURIComponent(place.name)}` : `/app?place_path=${encodeURIComponent(place.place_path)}`;
            const cardAction = 'cursor-pointer text-start font-semibold hover:text-primary after:absolute after:inset-0';
            return (
              <Card key={place.name} className="group relative overflow-hidden hover:border-primary/50">
                <div className="relative flex aspect-[16/10] items-center justify-center overflow-hidden border-b border-border bg-muted/70">
                  {place.cover_id
                    ? <img src={`/api/v1/images/${place.cover_id}/thumbnail`} alt="" loading="lazy" className="size-full object-cover" />
                    : <MapPin className="size-9 text-muted-foreground/45" />}
                  <Badge variant="secondary" size="sm" className="absolute bottom-2.5 end-2.5 bg-background/85">{place.count} 张</Badge>
                </div>
                <CardContent className="flex items-center justify-between gap-2 p-4">
                  <div className="min-w-0">
                    <h4>{canDrill
                      ? <button type="button" className={cardAction} onClick={() => setPath([...path, place.name])}>{place.name}</button>
                      : <Link className={cardAction} to={href}>{place.name}</Link>}</h4>
                    {!district && <p className="text-xs text-muted-foreground">{place.child_count} 个{city ? '街道 / 乡镇' : '区县'}</p>}
                  </div>
                  {canDrill && <Button asChild size="sm" variant="outline" className="relative"><Link to={href} aria-label={`查看${place.name}全部照片`}>查看全部</Link></Button>}
                </CardContent>
              </Card>
            );
          })}
        </div>
      )}
    </section>
  );
}

function SmartAlbumsTab({ ownerId }: { ownerId: string }) {
  const client = useQueryClient();
  const [backfilling, setBackfilling] = useState(false);

  const smart = useQuery({
    queryKey: ['smart-albums', ownerId],
    queryFn: () => api<SmartAlbumsSummary>('/albums/smart'),
    refetchOnWindowFocus: true,
    refetchInterval: ({ state: { data } }) =>
      data && (data.pending_count || data.places_summary.pending_count ||
        (data.people_summary.enabled && data.people_summary.models_ready && data.people_summary.pending_count)) ? 4000 : false,
  });

  async function triggerBackfill() {
    if (backfilling) return;
    setBackfilling(true);
    try {
      const res = await api<SmartBackfillResult>(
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
  const people = data.people_summary;
  const places = data.places_summary;
  const showPeople = people.enabled || people.ready_count > 0 || people.singleton_count > 0 || people.pending_count > 0;
  const showPlaces = places.geocoder_enabled || places.cities.length > 0 || data.locations.length > 0 || places.pending_count > 0;
  const peopleHint = !people.models_ready ? `请管理员前往「系统设置 → 智能相册」${people.enabled ? '' : '开启人物聚类并'}一键准备模型。`
    : !people.enabled ? '请管理员在「系统设置 → 智能相册」开启本地人物聚类。' : undefined;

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

        <div className="flex flex-wrap gap-2">
          <SmartBackfillButton scope="people" ownerId={ownerId} hint={peopleHint} />
          <SmartBackfillButton scope="places" ownerId={ownerId}
            hint={places.geocoder_enabled ? undefined : '开启逆地理编码后可补全区县和街道。'} />
          <SmartBackfillButton scope="exif" ownerId={ownerId} />
          {data.ai_enabled && data.unclassified_count > 0 && (
            <Button size="sm" variant="outline" disabled={backfilling} onClick={() => void triggerBackfill()}>
              <RefreshCw className={backfilling ? 'animate-spin' : undefined} />
              扫描归类存量图片（{data.unclassified_count}）
            </Button>
          )}
        </div>
      </div>

      {!showPeople && !showPlaces && data.categories.length === 0 ? (
        <Card>
          <CardContent className="py-16 flex flex-col items-center text-center gap-2">
            <Sparkles className="size-8 text-muted-foreground/50" />
            <h3 className="text-base font-semibold text-mono">暂无智能分类聚合</h3>
            <p className="text-xs text-muted-foreground max-w-md">
              可扫描存量图片、在图片详情标注类别，或由管理员在系统设置中开启人物聚类与多级地点。
            </p>
          </CardContent>
        </Card>
      ) : (
        <>
          {showPeople && <PeopleAlbums ownerId={ownerId} summary={people} hint={peopleHint} />}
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

          {showPlaces && <PlaceAlbums ownerId={ownerId} summary={places} locations={data.locations} />}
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
  const [sharingAlbum, setSharingAlbum] = useState<Album | null>(null);
  const [editing, setEditing] = useState<Album | null>(null);
  const [deleting, setDeleting] = useState<Album | null>(null);
  const [busyDelete, setBusyDelete] = useState(false);

  const me = useMe();
  const ownerId = me.data?.user.id || '';
  const albums = useQuery({
    queryKey: ['albums', ownerId],
    queryFn: () => api<Album[]>('/albums'),
  });

  const allAlbums = albums.data ?? EMPTY_ALBUMS;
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
              disabled={breadcrumbs.length >= 5}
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
      {activeTab === 'smart' && <SmartAlbumsTab key={ownerId} ownerId={ownerId} />}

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
                    disabled={breadcrumbs.length >= 5}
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
                              disabled={breadcrumbs.length + 1 >= 5}
                              onSelect={() => {
                                setCreateParentId(album.id);
                                setCreating(true);
                              }}
                            >
                              <FolderPlus />
                              新建子相册
                            </DropdownMenuItem>
                            <DropdownMenuItem onSelect={() => setSharingAlbum(album)}>私密分享相册</DropdownMenuItem>
                            <DropdownMenuItem
                              disabled={!album.image_count}
                              onSelect={() => {
                                void downloadZipArchive(
                                  `/albums/${album.id}/download-zip`,
                                  'GET',
                                  undefined,
                                  `${album.name || 'album'}.zip`,
                                ).catch((err) => toast.error(errorMessage(err)));
                              }}
                            >
                              <Download />
                              打包下载相册 (ZIP)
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

      {sharingAlbum && <AlbumShareDialog album={sharingAlbum} onClose={() => setSharingAlbum(null)} />}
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
