import { useEffect, useMemo, useState } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import {
  ArrowDown,
  ArrowUp,
  Check,
  Clock,
  Copy,
  Eye,
  EyeOff,
  Flame,
  Globe,
  Maximize2,
  RefreshCw,
} from 'lucide-react';
import { toast } from 'sonner';
import { Alert, AlertTitle } from '@/components/ui/alert';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select';
import { Textarea } from '@/components/ui/textarea';
import {
  buildSharePayload,
  ShareConfigBuilder,
  type SharePresetKey,
} from '@/features/gallery/share-config-popover';
import {
  api,
  errorMessage,
  imageLink,
  latestPictures,
  LINK_FORMATS,
  sharingProblem,
  useMe,
  type ImageShareItem,
  type Picture,
} from '@/lib/api';
import { copyTextToClipboard } from '@/lib/image-actions';
import { cn } from '@/lib/utils';

const PREFERRED_FORMAT_KEY = 'piccove.preferred.link.format';
const PREFERRED_SPACER_KEY = 'piccove.preferred.link.spacer';
const PREFERRED_PREVIEW_KEY = 'piccove.preferred.link.preview';

const SHORT_FORMAT_LABELS: Record<string, string> = {
  url: 'URL 直链',
  legacy: '原路径直链',
  markdown: 'Markdown',
  bbcode: 'BBCode 论坛',
  html: 'HTML',
  'markdown-thumbnail': 'MD 缩略图跳转',
  'bbcode-thumbnail': 'BBCode 缩略图跳转',
  'html-thumbnail': 'HTML 缩略图跳转',
};

export function BatchLinksPanel({
  pictures,
  all = false,
  preserveFormatOnChange = true,
  dialogMode = false,
  onPreviewPicture,
  onSwapPictures,
}: {
  pictures: Picture[];
  all?: boolean;
  preserveFormatOnChange?: boolean;
  dialogMode?: boolean;
  onPreviewPicture?: (picture: Picture) => void;
  onSwapPictures?: (firstId: string, secondId: string) => void;
}) {
  const [preferredFormat, setFormatState] = useState<string>(() => {
    if (!preserveFormatOnChange) return 'url';
    try {
      const saved = localStorage.getItem(PREFERRED_FORMAT_KEY);
      if (saved && (saved === 'legacy' || LINK_FORMATS.some(([k]) => k === saved))) {
        return saved;
      }
    } catch {
      // Ignore storage failures.
    }
    return 'url';
  });
  const [doubleNewline, setDoubleNewlineState] = useState<boolean>(() => {
    try {
      return localStorage.getItem(PREFERRED_SPACER_KEY) === '1';
    } catch {
      return false;
    }
  });
  const [showPreviewList, setShowPreviewListState] = useState<boolean>(() => {
    try {
      return localStorage.getItem(PREFERRED_PREVIEW_KEY) !== '0';
    } catch {
      return true;
    }
  });
  const [localOrderIds, setLocalOrderIds] = useState<string[]>([]);
  const [hoverPreview, setHoverPreview] = useState<{
    item: Picture;
    index: number;
    x: number;
    y: number;
  } | null>(null);
  const [fallbackPreview, setFallbackPreview] = useState<Picture | null>(null);

  const [publishing, setPublishing] = useState(false);
  const [showShareBuilder, setShowShareBuilder] = useState(false);
  const [sharePreset, setSharePreset] = useState<SharePresetKey>('24h');
  const [customDuration, setCustomDuration] = useState(3);
  const [customUnit, setCustomUnit] = useState<'minutes' | 'hours' | 'days' | 'forever'>('days');
  const [customMaxViews, setCustomMaxViews] = useState('');
  const [customReadMode, setCustomReadMode] = useState<'direct' | 'confirm'>('direct');
  const [sharePassword, setSharePassword] = useState('');
  const [shareAllowDownload, setShareAllowDownload] = useState(true);
  const [creatingShares, setCreatingShares] = useState(false);
  // Maps image.id -> generated temporary share URL so private images can be formatted in order!
  const [shareUrlById, setShareUrlById] = useState<Record<string, ImageShareItem>>({});

  const me = useMe();
  const client = useQueryClient();

  useEffect(() => {
    if (!preserveFormatOnChange) {
      setFormatState('url');
    }
  }, [pictures, preserveFormatOnChange]);

  const setFormat = (next: string) => {
    setFormatState(next);
    try {
      localStorage.setItem(PREFERRED_FORMAT_KEY, next);
    } catch {
      // Ignore storage failures.
    }
  };

  const setDoubleNewline = (next: boolean) => {
    setDoubleNewlineState(next);
    try {
      localStorage.setItem(PREFERRED_SPACER_KEY, next ? '1' : '0');
    } catch {
      // Ignore storage failures.
    }
  };

  const setShowPreviewList = (next: boolean) => {
    setShowPreviewListState(next);
    if (!next) setHoverPreview(null);
    try {
      localStorage.setItem(PREFERRED_PREVIEW_KEY, next ? '1' : '0');
    } catch {
      // Ignore storage failures.
    }
  };

  const uniqueIdsKey = pictures.map((p) => p.id).join(',');
  const sortedSetKey = useMemo(
    () => [...pictures.map((p) => p.id)].sort().join(','),
    [pictures],
  );
  useEffect(() => {
    setLocalOrderIds([]);
  }, [sortedSetKey]);

  const query = useQuery({
    queryKey: ['image-links', all, uniqueIdsKey],
    enabled: pictures.length > 0,
    queryFn: ({ signal }) => latestPictures(pictures, all, signal),
    refetchInterval: (q) =>
      q.state.data?.some((item) =>
        ['pending', 'running'].includes(item.moderation_status),
      )
        ? 5000
        : false,
  });

  // Strictly preserve the exact slot order passed in `pictures` (plus local swap override when used outside UploadPage)!
  const rawOrderedItems = query.data || pictures;
  const orderedItems = useMemo(() => {
    if (onSwapPictures || localOrderIds.length === 0) {
      return rawOrderedItems;
    }
    const pos = new Map(localOrderIds.map((id, i) => [id, i]));
    return [...rawOrderedItems].sort(
      (a, b) => (pos.get(a.id) ?? 999999) - (pos.get(b.id) ?? 999999),
    );
  }, [rawOrderedItems, localOrderIds, onSwapPictures]);

  const hasLegacy = orderedItems.some((item) => !!item.legacy_url);
  const formats = hasLegacy ? [...LINK_FORMATS, ['legacy', '原路径直链'] as const] : LINK_FORMATS;
  const format = preferredFormat === 'legacy' && !hasLegacy ? 'url' : preferredFormat;
  const effectiveItems: Picture[] = [];
  let skippedCount = 0;
  const privateEligible: Picture[] = [];
  const seenPrivateIds = new Set<string>();

  for (const item of orderedItems) {
    const shareOverride = shareUrlById[item.id];
    const canTempShare =
      !item.is_public &&
      !item.deleted_at &&
      !['blocked', 'review'].includes(item.moderation_status) &&
      !(
        item.moderation_hold &&
        ['pending', 'running', 'failed'].includes(item.moderation_status)
      ) &&
      item.user_id === me.data?.user.id;

    if (canTempShare && !seenPrivateIds.has(item.id)) {
      seenPrivateIds.add(item.id);
      privateEligible.push(item);
    }

    if (!sharingProblem(item) || (shareOverride && canTempShare)) {
      effectiveItems.push(item);
    } else {
      skippedCount += 1;
    }
  }

  const separator = doubleNewline ? '\n\n' : '\n';
  function formatSingleLine(item: Picture, overrides = shareUrlById) {
    const shareOverride = !item.is_public && overrides[item.id];
    if (!shareOverride) return imageLink(item, format);
    if (format === 'legacy') return shareOverride.url;
    if (shareOverride.read_mode === 'confirm') {
      return format.startsWith('markdown')
        ? imageLink({ ...item, url: shareOverride.url }, 'markdown-link')
        : shareOverride.url;
    }
    return imageLink({ ...item, url: shareOverride.url, thumbnail_url: shareOverride.url }, format);
  }
  const hasConfirmLinks = effectiveItems.some((item) => !item.is_public && shareUrlById[item.id]?.read_mode === 'confirm');

  const lineEntries = effectiveItems.map((item) => ({
    item,
    line: formatSingleLine(item),
  }));

  const text = lineEntries.map((entry) => entry.line).join(separator);

  function moveEffectiveRow(index: number, delta: -1 | 1) {
    const targetIndex = index + delta;
    if (targetIndex < 0 || targetIndex >= effectiveItems.length) return;
    const firstId = effectiveItems[index].id;
    const secondId = effectiveItems[targetIndex].id;
    setHoverPreview(null);
    if (onSwapPictures) {
      onSwapPictures(firstId, secondId);
      return;
    }
    const ids = orderedItems.map((i) => i.id);
    const idxA = ids.indexOf(firstId);
    const idxB = ids.indexOf(secondId);
    if (idxA < 0 || idxB < 0) return;
    const next = [...ids];
    [next[idxA], next[idxB]] = [next[idxB], next[idxA]];
    setLocalOrderIds(next);
  }

  function openRowPreview(item: Picture) {
    setHoverPreview(null);
    if (onPreviewPicture) {
      onPreviewPicture(item);
    } else {
      setFallbackPreview(item);
    }
  }

  const singleItem = orderedItems.length === 1 ? orderedItems[0] : null;
  const singleProblem = singleItem ? sharingProblem(singleItem) : null;

  async function publishAllPrivateAndCopy() {
    if (!privateEligible.length || publishing) return;
    setPublishing(true);
    try {
      if (privateEligible.length > 1) {
        await api('/images/batch', 'POST', {
          ids: privateEligible.map((i) => i.id),
          action: 'visibility',
          is_public: true,
        });
      } else {
        await api(`/images/${privateEligible[0].id}/visibility`, 'PATCH', {
          is_public: true,
        });
      }
      const [refreshed] = await Promise.all([
        query.refetch(),
        client.invalidateQueries({ queryKey: ['images'] }),
      ]);
      if (refreshed.error) throw refreshed.error;
      const byId = new Map(refreshed.data?.map((item) => [item.id, item]));
      const ready = orderedItems.flatMap((item) => {
        const latest = byId.get(item.id);
        return latest && !sharingProblem(latest) ? [latest] : [];
      });
      if (ready.length > 0) {
        await copyTextToClipboard(
          ready.map((i) => imageLink(i, format)).join(separator),
          `已设为公开并复制 ${ready.length} 条外链`,
        );
      } else {
        toast.success('已设为公开');
      }
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      setPublishing(false);
    }
  }

  async function generateSharesForPrivate() {
    if (!privateEligible.length || creatingShares) return;
    setCreatingShares(true);
    let createdCount = 0;
    try {
      const payload = buildSharePayload(
        sharePreset,
        customDuration,
        customUnit,
        customMaxViews,
        customReadMode,
        sharePassword,
        shareAllowDownload,
      );
      const nextMap = { ...shareUrlById };
      for (const pic of privateEligible) {
        const created = await api<ImageShareItem>(
          `/images/${pic.id}/shares`,
          'POST',
          payload,
        );
        nextMap[pic.id] = created;
        setShareUrlById({ ...nextMap });
        createdCount += 1;
        await client.invalidateQueries({ queryKey: ['image-shares', pic.id] });
      }
      setShowShareBuilder(false);
      setSharePassword('');
      const lines = orderedItems
        .filter((item) => !sharingProblem(item) || (seenPrivateIds.has(item.id) && nextMap[item.id]))
        .map((item) => formatSingleLine(item, nextMap))
        .join(separator);
      await copyTextToClipboard(
        lines,
        `已为 ${createdCount} 张私有图片生成私密分享链接并复制`,
      );
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      if (createdCount > 0) {
        void client.invalidateQueries({ queryKey: ['images'] });
        void client.invalidateQueries({ queryKey: ['my-shares'] });
      }
      setCreatingShares(false);
    }
  }

  if (pictures.length === 0) {
    return null;
  }

  if (query.isPending && !query.data) {
    return (
      <div
        className="py-8 text-center text-sm text-muted-foreground"
        role="status"
      >
        正在同步图片最新状态…
      </div>
    );
  }

  if (query.isError) {
    return (
      <div role="alert" className="space-y-3 py-4">
        <p className="text-sm text-destructive">
          {errorMessage(query.error, '无法核对图片状态')}
        </p>
        <Button
          size="sm"
          variant="outline"
          onClick={() => void query.refetch()}
        >
          <RefreshCw />
          重试
        </Button>
      </div>
    );
  }

  return (
    <div className="space-y-3.5 min-w-0">
      {/* Format Switcher Bar */}
      <div className="flex flex-wrap items-center justify-between gap-2.5 min-w-0">
        {dialogMode ? (
          <Select value={format} onValueChange={setFormat}>
            <SelectTrigger
              aria-label="外链格式"
              size="sm"
              className="w-full sm:w-[220px]"
            >
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {formats.map(([value, fullLabel]) => (
                <SelectItem key={value} value={value}>
                  {fullLabel}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        ) : (
          <div
            role="tablist"
            aria-label="外链格式切换"
            className="flex flex-wrap items-center gap-1 rounded-xl border border-border bg-muted/45 p-1"
          >
            {formats.map(([value, fullLabel]) => {
              const active = format === value;
              return (
                <button
                  key={value}
                  type="button"
                  role="tab"
                  aria-selected={active}
                  title={fullLabel}
                  onClick={() => setFormat(value)}
                  className={cn(
                    'cursor-pointer rounded-lg px-2.5 py-1.5 text-xs font-medium transition-colors',
                    active
                      ? 'bg-background text-primary shadow-2xs font-semibold'
                      : 'text-muted-foreground hover:text-foreground',
                  )}
                >
                  {SHORT_FORMAT_LABELS[value] || fullLabel}
                </button>
              );
            })}
          </div>
        )}

        <div className="flex flex-wrap items-center gap-2 ms-auto">
          <div
            role="group"
            aria-label="行距分隔模式"
            className="inline-flex h-8 items-center rounded-lg border border-border bg-muted/40 p-0.5 text-xs"
          >
            <button
              type="button"
              onClick={() => setDoubleNewline(false)}
              className={cn(
                'cursor-pointer rounded-md px-2 py-1 transition-colors',
                !doubleNewline
                  ? 'bg-background text-mono font-medium shadow-2xs'
                  : 'text-muted-foreground hover:text-foreground',
              )}
            >
              逐行紧凑
            </button>
            <button
              type="button"
              onClick={() => setDoubleNewline(true)}
              className={cn(
                'cursor-pointer rounded-md px-2 py-1 transition-colors',
                doubleNewline
                  ? 'bg-background text-mono font-medium shadow-2xs'
                  : 'text-muted-foreground hover:text-foreground',
              )}
            >
              空行分隔
            </button>
          </div>

          <Badge variant="secondary" appearance="light" size="sm">
            已按序就绪 {effectiveItems.length} / {orderedItems.length} 条
          </Badge>

          {effectiveItems.length > 0 && (
            <Button
              type="button"
              variant="outline"
              size="sm"
              aria-label={showPreviewList ? '收起缩略图核对' : '展开缩略图核对'}
              onClick={() => setShowPreviewList(!showPreviewList)}
              className="h-8 gap-1.5 text-xs"
            >
              {showPreviewList ? (
                <EyeOff className="size-3.5" />
              ) : (
                <Eye className="size-3.5" />
              )}
              {showPreviewList ? '收起缩略图' : '缩略图核对'}
            </Button>
          )}

          <Button
            variant="primary"
            size="sm"
            disabled={query.isFetching || !effectiveItems.length}
            onClick={() =>
              void copyTextToClipboard(
                text,
                `已按排列顺序复制 ${effectiveItems.length} 条 ${SHORT_FORMAT_LABELS[format] || '链接'}`,
              )
            }
          >
            <Copy />
            复制全部链接
          </Button>
        </div>
      </div>

      {hasConfirmLinks && (
        <p role="status" className="text-xs text-muted-foreground">确认页链接以直链或 Markdown 文本超链接分享，接收者点击后查看图片。</p>
      )}
      {/* Private / Restricted Handling Banner */}
      {privateEligible.length > 0 && (
        <Alert variant="info" appearance="light">
          <div className="w-full min-w-0 space-y-3">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <AlertTitle className="min-w-0 break-words">
                {singleProblem ||
                  `所选包含 ${privateEligible.length} 张私有图片（私有原图默认不暴露公开直链）`}
              </AlertTitle>
              <div className="flex flex-wrap items-center gap-2">
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  disabled={creatingShares || publishing}
                  onClick={() => setShowShareBuilder((v) => !v)}
                >
                  {sharePreset === 'burn' ? <Flame /> : <Clock />}
                  {showShareBuilder
                    ? '收起私密分享设置'
                    : '生成限时 / 阅后即焚链接'}
                </Button>
                <Button
                  type="button"
                  size="sm"
                  variant="primary"
                  disabled={publishing || creatingShares}
                  onClick={() => void publishAllPrivateAndCopy()}
                >
                  <Globe />
                  {publishing ? '正在公开…' : '设为公开并复制'}
                </Button>
              </div>
            </div>

            {showShareBuilder && (
              <div className="rounded-xl border border-border bg-background p-3.5 space-y-3">
                <ShareConfigBuilder
                  preset={sharePreset}
                  onPresetChange={setSharePreset}
                  customDuration={customDuration}
                  onCustomDurationChange={setCustomDuration}
                  customUnit={customUnit}
                  onCustomUnitChange={setCustomUnit}
                  customMaxViews={customMaxViews}
                  onCustomMaxViewsChange={setCustomMaxViews}
                  customReadMode={customReadMode}
                  onCustomReadModeChange={setCustomReadMode}
                  password={sharePassword}
                  onPasswordChange={setSharePassword}
                  allowDownload={shareAllowDownload}
                  onAllowDownloadChange={setShareAllowDownload}
                />
                <div className="flex justify-end">
                  <Button
                    type="button"
                    size="sm"
                    variant="primary"
                    autoHeight
                    className="max-w-full whitespace-normal text-start"
                    disabled={creatingShares}
                    onClick={() => void generateSharesForPrivate()}
                  >
                    <Check />
                    {creatingShares
                      ? '正在生成…'
                      : `按此模式生成 ${privateEligible.length} 条私密链接并复制`}
                  </Button>
                </div>
              </div>
            )}
          </div>
        </Alert>
      )}

      {privateEligible.length === 0 && singleProblem && (
        <Alert variant="warning" appearance="light">
          <AlertTitle>{singleProblem}</AlertTitle>
        </Alert>
      )}

      {!singleItem && skippedCount > 0 && (
        <p className="text-xs text-muted-foreground" role="status">
          已跳过 {skippedCount} 张私有或受限图片。
        </p>
      )}

      {/* Visual Per-Line Thumbnail & Order Verification Strip (Purely additive — never alters batch copy Textarea!) */}
      {showPreviewList && lineEntries.length > 0 && (
        <div
          data-slot="batch-links-preview-list"
          onScroll={() => setHoverPreview(null)}
          className={cn(
            'rounded-xl border border-border bg-muted/20 overflow-y-auto divide-y divide-border/80',
            dialogMode ? 'max-h-[210px]' : 'max-h-[290px]',
          )}
        >
          {lineEntries.map(({ item, line }, idx) => {
            const thumbSrc = item.thumbnail_url || item.url;
            return (
              <div
                key={`${item.id}-${idx}`}
                className="flex items-center gap-3 px-3 py-2 hover:bg-accent/40 transition-colors"
              >
                {/* Exact Line Number matching Textarea below */}
                <span className="w-7 shrink-0 text-center font-mono text-xs font-semibold text-primary tabular-nums">
                  #{idx + 1}
                </span>

                {/* Thumbnail Button: Hover for instant floating zoom, Click for full preview */}
                <button
                  type="button"
                  aria-label={`预览第 ${idx + 1} 张 ${item.original_name}`}
                  onClick={() => openRowPreview(item)}
                  onPointerEnter={(e) => {
                    if (e.pointerType !== 'mouse') return;
                    const rect = e.currentTarget.getBoundingClientRect();
                    const previewW = 272;
                    const previewH = 224;
                    const x =
                      rect.right + 12 + previewW <= window.innerWidth
                        ? rect.right + 12
                        : Math.max(12, rect.left - previewW - 12);
                    const y = Math.min(
                      Math.max(12, rect.top - 24),
                      Math.max(12, window.innerHeight - previewH - 12),
                    );
                    setHoverPreview({ item, index: idx + 1, x, y });
                  }}
                  onPointerLeave={() => setHoverPreview(null)}
                  className="cursor-pointer group/thumb relative h-12 w-16 sm:h-13 sm:w-18 shrink-0 overflow-hidden rounded-lg border border-border bg-muted shadow-2xs focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-primary"
                >
                  <img
                    src={thumbSrc}
                    alt=""
                    loading="lazy"
                    className="h-full w-full object-cover transition-transform duration-200 group-hover/thumb:scale-105"
                  />
                  <span className="absolute inset-0 flex items-center justify-center bg-black/0 group-hover/thumb:bg-black/25 transition-colors">
                    <Maximize2 className="size-3.5 text-white opacity-0 group-hover/thumb:opacity-100 drop-shadow-xs transition-opacity" />
                  </span>
                </button>

                {/* Filename + Exact Output Line Preview */}
                <div className="min-w-0 flex-1 space-y-0.5">
                  <div className="flex items-center gap-2 text-xs">
                    <span
                      className="font-medium text-mono truncate"
                      title={item.original_name}
                    >
                      {item.original_name}
                    </span>
                    {item.width > 0 && item.height > 0 && (
                      <span className="hidden sm:inline text-[11px] text-muted-foreground tabular-nums shrink-0">
                        {item.width} × {item.height}
                      </span>
                    )}
                  </div>
                  <code
                    title={line}
                    className="block font-mono text-[11.5px] text-muted-foreground truncate select-all"
                  >
                    {line}
                  </code>
                </div>

                {/* Quick Reorder (if order looks off!) + Single-Line Copy */}
                <div className="flex items-center gap-0.5 shrink-0">
                  {lineEntries.length > 1 && (
                    <>
                      <Button
                        type="button"
                        size="sm"
                        mode="icon"
                        variant="ghost"
                        disabled={idx === 0}
                        aria-label={`上移第 ${idx + 1} 条`}
                        title="上移一行（同步更新下方批量文本顺序）"
                        onClick={() => moveEffectiveRow(idx, -1)}
                        className="size-7 text-muted-foreground hover:text-foreground"
                      >
                        <ArrowUp className="size-3.5" />
                      </Button>
                      <Button
                        type="button"
                        size="sm"
                        mode="icon"
                        variant="ghost"
                        disabled={idx === lineEntries.length - 1}
                        aria-label={`下移第 ${idx + 1} 条`}
                        title="下移一行（同步更新下方批量文本顺序）"
                        onClick={() => moveEffectiveRow(idx, 1)}
                        className="size-7 text-muted-foreground hover:text-foreground"
                      >
                        <ArrowDown className="size-3.5" />
                      </Button>
                    </>
                  )}
                  <Button
                    type="button"
                    size="sm"
                    mode="icon"
                    variant="ghost"
                    aria-label={`复制第 ${idx + 1} 条 ${item.original_name}`}
                    title="单独复制此条链接"
                    onClick={() =>
                      void copyTextToClipboard(
                        line,
                        `已复制 #${idx + 1} ${item.original_name}`,
                      )
                    }
                    className="size-7 text-muted-foreground hover:text-primary"
                  >
                    <Copy className="size-3.5" />
                  </Button>
                </div>
              </div>
            );
          })}
        </div>
      )}

      {/* Floating Hover Zoom Card (Fixed position so scroll containers never clip it) */}
      {hoverPreview && (
        <div
          style={{ left: hoverPreview.x, top: hoverPreview.y }}
          className="pointer-events-none fixed z-50 w-[272px] overflow-hidden rounded-xl border border-border bg-popover text-popover-foreground shadow-xl"
        >
          <div className="aspect-[4/3] w-full bg-muted/60 flex items-center justify-center overflow-hidden">
            <img
              src={hoverPreview.item.thumbnail_url || hoverPreview.item.url}
              alt=""
              className="max-h-full max-w-full object-contain"
            />
          </div>
          <div className="px-3 py-2 border-t border-border flex items-center justify-between gap-2 text-xs">
            <span className="font-semibold text-primary shrink-0">
              #{hoverPreview.index}
            </span>
            <span className="font-medium truncate flex-1">
              {hoverPreview.item.original_name}
            </span>
          </div>
        </div>
      )}

      <Textarea
        aria-label="批量图片链接"
        readOnly
        rows={Math.min(8, Math.max(3, effectiveItems.length * (doubleNewline ? 2 : 1)))}
        value={text}
        onFocus={(e) => e.currentTarget.select()}
        className="font-mono text-xs leading-relaxed"
      />

      {/* Built-in Large Preview Dialog when parent does not provide Lightbox */}
      <Dialog
        open={!!fallbackPreview}
        onOpenChange={(open) => {
          if (!open) setFallbackPreview(null);
        }}
      >
        <DialogContent className="sm:max-w-3xl">
          <DialogHeader>
            <DialogTitle className="truncate">
              {fallbackPreview?.original_name || '图片预览'}
            </DialogTitle>
          </DialogHeader>
          {fallbackPreview && (
            <div className="flex items-center justify-center max-h-[75dvh] overflow-hidden rounded-xl bg-muted/50 p-2">
              {fallbackPreview.media_kind === 'video' ? (
                <video
                  controls
                  playsInline
                  preload="metadata"
                  poster={fallbackPreview.thumbnail_url || undefined}
                  src={fallbackPreview.url}
                  className="max-h-[70dvh] max-w-full rounded-lg"
                />
              ) : (
                <img
                  src={fallbackPreview.thumbnail_url || fallbackPreview.url}
                  alt={fallbackPreview.original_name}
                  className="max-h-[70dvh] max-w-full object-contain"
                />
              )}
            </div>
          )}
        </DialogContent>
      </Dialog>
    </div>
  );
}
