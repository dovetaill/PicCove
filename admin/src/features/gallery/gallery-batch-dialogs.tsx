import { useMemo, useState, type FormEvent } from 'react';
import { useQueryClient } from '@tanstack/react-query';
import { Calendar, Clock, FileEdit } from 'lucide-react';
import { toast } from 'sonner';
import { Button } from '@/components/ui/button';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select';
import {
  api,
  errorMessage,
  type BatchImageResult,
  type TimelineDayBucket,
} from '@/lib/api';
import { invalidateImageQueries } from '@/lib/image-actions';
import { cn } from '@/lib/utils';

export function TimelineDateScrubber({
  days,
  isPending,
  activeDate,
  onSelectDate,
}: {
  days: TimelineDayBucket[];
  isPending: boolean;
  activeDate: string;
  onSelectDate: (date: string) => void;
}) {
  const years = useMemo(() => {
    const map = new Map<string, number>();
    for (const d of days) {
      const y = d.date.slice(0, 4);
      map.set(y, (map.get(y) ?? 0) + d.count);
    }
    return Array.from(map.entries()).sort((a, b) => b[0].localeCompare(a[0]));
  }, [days]);

  const [selectedYear, setSelectedYear] = useState<string>(
    () => (activeDate ? activeDate.slice(0, 4) : '') || '',
  );
  const effectiveYear =
    selectedYear && years.some(([y]) => y === selectedYear)
      ? selectedYear
      : years[0]?.[0] || '';

  const months = useMemo(() => {
    if (!effectiveYear) return [];
    const map = new Map<string, number>();
    for (const d of days) {
      if (!d.date.startsWith(`${effectiveYear}-`)) continue;
      const ym = d.date.slice(0, 7);
      map.set(ym, (map.get(ym) ?? 0) + d.count);
    }
    return Array.from(map.entries()).sort((a, b) => b[0].localeCompare(a[0]));
  }, [days, effectiveYear]);

  const [selectedMonth, setSelectedMonth] = useState<string>(
    () => (activeDate ? activeDate.slice(0, 7) : '') || '',
  );
  const effectiveMonth =
    selectedMonth && months.some(([ym]) => ym === selectedMonth)
      ? selectedMonth
      : months[0]?.[0] || '';

  const daysInMonth = useMemo(() => {
    if (!effectiveMonth) return [];
    return days.filter((d) => d.date.startsWith(`${effectiveMonth}-`));
  }, [days, effectiveMonth]);

  if (isPending) {
    return (
      <div className="border-t border-border pt-2.5 text-xs text-muted-foreground">
        正在读取时间轴分布…
      </div>
    );
  }

  if (days.length === 0) {
    return (
      <div className="border-t border-border pt-2.5 text-xs text-muted-foreground">
        当前筛选条件下暂无日期分布记录
      </div>
    );
  }

  return (
    <div className="border-t border-border pt-2.5 space-y-2">
      <div className="flex flex-wrap items-center gap-1.5">
        <button
          type="button"
          onClick={() => onSelectDate('')}
          className={cn(
            'cursor-pointer rounded-full border px-2.5 py-1 text-xs transition-colors',
            !activeDate
              ? 'border-primary bg-primary/10 text-primary font-medium'
              : 'border-border text-muted-foreground hover:text-foreground',
          )}
        >
          全部日期
        </button>
        <span className="text-xs text-muted-foreground inline-flex items-center gap-1 ms-1">
          <Calendar className="size-3" />
          年份：
        </span>
        {years.map(([y, count]) => (
          <button
            key={y}
            type="button"
            onClick={() => {
              setSelectedYear(y);
              setSelectedMonth('');
            }}
            className={cn(
              'cursor-pointer rounded-md border px-2 py-0.5 text-xs tabular-nums transition-colors',
              effectiveYear === y
                ? 'border-primary/60 bg-primary/10 text-primary font-medium'
                : 'border-border bg-muted/30 text-muted-foreground hover:text-foreground',
            )}
          >
            {y} ({count})
          </button>
        ))}
      </div>

      {months.length > 0 && (
        <div className="flex flex-wrap items-center gap-1.5">
          <span className="text-xs text-muted-foreground">月份：</span>
          {months.map(([ym, count]) => (
            <button
              key={ym}
              type="button"
              onClick={() => setSelectedMonth(ym)}
              className={cn(
                'cursor-pointer rounded-md border px-2 py-0.5 text-xs tabular-nums transition-colors',
                effectiveMonth === ym
                  ? 'border-primary/60 bg-primary/10 text-primary font-medium'
                  : 'border-border bg-muted/30 text-muted-foreground hover:text-foreground',
              )}
            >
              {Number(ym.slice(5, 7))}月 ({count})
            </button>
          ))}
        </div>
      )}

      {daysInMonth.length > 0 && (
        <div className="flex items-center gap-1.5 overflow-x-auto pb-1">
          {daysInMonth.map((b) => (
            <button
              key={b.date}
              type="button"
              onClick={() => onSelectDate(b.date)}
              className={cn(
                'cursor-pointer shrink-0 rounded-full border px-2.5 py-1 text-xs tabular-nums transition-colors',
                activeDate === b.date
                  ? 'border-primary bg-primary/10 text-primary font-medium'
                  : 'border-border text-muted-foreground hover:text-foreground',
              )}
            >
              {b.date.slice(5)} ({b.count})
            </button>
          ))}
        </div>
      )}
    </div>
  );
}

export function BatchTakenAtDialog({
  ids,
  open,
  onClose,
  onDone,
}: {
  ids: string[];
  open: boolean;
  onClose: () => void;
  onDone: () => void;
}) {
  const client = useQueryClient();
  const [mode, setMode] = useState<'set' | 'shift' | 'clear'>('set');
  const [dateTimeLocal, setDateTimeLocal] = useState('');
  const [shiftMinutes, setShiftMinutes] = useState('60');
  const [busy, setBusy] = useState(false);

  async function handleSubmit(e: FormEvent) {
    e.preventDefault();
    if (!ids.length || busy) return;
    setBusy(true);
    try {
      let body: Record<string, unknown> = { action: 'taken_at', ids };
      if (mode === 'clear') {
        body = { ...body, clear_taken_at: true };
      } else if (mode === 'shift') {
        const mins = Number(shiftMinutes);
        if (!Number.isInteger(mins) || mins === 0 || Math.abs(mins) > 525_600) {
          toast.error('偏移分钟数须为 -525600 至 525600 之间的非零整数');
          setBusy(false);
          return;
        }
        body = { ...body, shift_minutes: mins };
      } else {
        const parsed = new Date(dateTimeLocal);
        if (!dateTimeLocal || Number.isNaN(parsed.getTime())) {
          toast.error('请选择有效的拍摄日期与时间');
          setBusy(false);
          return;
        }
        body = { ...body, taken_at: parsed.toISOString() };
      }
      const res = await api<BatchImageResult>('/images/batch', 'POST', body);
      await invalidateImageQueries(client);
      toast.success(`已更新 ${res.processed} 张媒体的拍摄时间`);
      onDone();
      onClose();
    } catch (err) {
      toast.error(errorMessage(err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <Dialog
      open={open}
      onOpenChange={(v) => {
        if (!v && !busy) onClose();
      }}
    >
      <DialogContent className="sm:max-w-[420px]">
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2">
            <Clock className="size-4 text-primary" />
            批量修改拍摄时间（{ids.length} 项）
          </DialogTitle>
          <DialogDescription>
            补录扫描老照片日期、修正相机跨时区偏差，或清空自定义拍摄时间
          </DialogDescription>
        </DialogHeader>
        <form onSubmit={(e) => void handleSubmit(e)} className="space-y-4">
          <div className="space-y-2">
            <Label>修改方式</Label>
            <Select value={mode} onValueChange={(v) => setMode(v as 'set' | 'shift' | 'clear')}>
              <SelectTrigger aria-label="拍摄时间修改方式">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="set">统一指定拍摄时间</SelectItem>
                <SelectItem value="shift">按分钟整体平移（修时区偏差）</SelectItem>
                <SelectItem value="clear">清空拍摄时间（回退上传时间）</SelectItem>
              </SelectContent>
            </Select>
          </div>

          {mode === 'set' && (
            <div className="space-y-2">
              <Label htmlFor="batch-taken-at-input">指定日期与时间</Label>
              <Input
                id="batch-taken-at-input"
                type="datetime-local"
                value={dateTimeLocal}
                onChange={(e) => setDateTimeLocal(e.target.value)}
                required
              />
            </div>
          )}

          {mode === 'shift' && (
            <div className="space-y-2">
              <Label htmlFor="batch-shift-mins">
                平移分钟数（正数往后推迟，负数往前提前，如 +480 为 +8 小时）
              </Label>
              <Input
                id="batch-shift-mins"
                type="number"
                min={-525600}
                max={525600}
                value={shiftMinutes}
                onChange={(e) => setShiftMinutes(e.target.value)}
                required
              />
            </div>
          )}

          <DialogFooter>
            <Button type="button" variant="outline" disabled={busy} onClick={onClose}>
              取消
            </Button>
            <Button type="submit" disabled={busy}>
              {busy ? '正在应用…' : '确认修改'}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

export function BatchRenameDialog({
  ids,
  open,
  onClose,
  onDone,
}: {
  ids: string[];
  open: boolean;
  onClose: () => void;
  onDone: () => void;
}) {
  const client = useQueryClient();
  const [prefix, setPrefix] = useState('');
  const [busy, setBusy] = useState(false);

  async function handleSubmit(e: FormEvent) {
    e.preventDefault();
    const trimmed = prefix.trim();
    if (!trimmed || !ids.length || busy) return;
    setBusy(true);
    try {
      const res = await api<BatchImageResult>('/images/batch', 'POST', {
        action: 'rename',
        ids,
        prefix: trimmed,
      });
      await invalidateImageQueries(client);
      toast.success(`已按序号重命名 ${res.processed} 项为「${trimmed}-01…」`);
      setPrefix('');
      onDone();
      onClose();
    } catch (err) {
      toast.error(errorMessage(err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <Dialog
      open={open}
      onOpenChange={(v) => {
        if (!v && !busy) onClose();
      }}
    >
      <DialogContent className="sm:max-w-[420px]">
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2">
            <FileEdit className="size-4 text-primary" />
            批量前缀重命名（{ids.length} 项）
          </DialogTitle>
          <DialogDescription>
            将按时间先后顺序自动命名为「前缀-01.原扩展名」、「前缀-02.原扩展名」……
          </DialogDescription>
        </DialogHeader>
        <form onSubmit={(e) => void handleSubmit(e)} className="space-y-4">
          <div className="space-y-2">
            <Label htmlFor="batch-rename-prefix">名称前缀</Label>
            <Input
              id="batch-rename-prefix"
              value={prefix}
              onChange={(e) => setPrefix(e.target.value)}
              maxLength={120}
              placeholder="例如：2026京都樱花行"
              required
            />
          </div>
          <DialogFooter>
            <Button type="button" variant="outline" disabled={busy} onClick={onClose}>
              取消
            </Button>
            <Button type="submit" disabled={busy || !prefix.trim()}>
              {busy ? '重命名中…' : '确认重命名'}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
