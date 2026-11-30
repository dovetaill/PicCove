import { useRef, useState, type PointerEvent } from 'react';
import { Brush, Eraser, Trash2, Undo2 } from 'lucide-react';
import { errorMessage } from '@/lib/api';
import { Button } from '@/components/ui/button';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import { Label } from '@/components/ui/label';
import { Textarea } from '@/components/ui/textarea';

type Stroke = { points: [number, number][]; width: number; erase: boolean };
type Step = Stroke | 'clear';
const brushSizes = [
  { label: '细', width: 10 },
  { label: '中', width: 24 },
  { label: '粗', width: 48 },
];

function drawStep(ctx: CanvasRenderingContext2D, step: Step, from = 0) {
  if (step === 'clear') {
    ctx.clearRect(0, 0, ctx.canvas.width, ctx.canvas.height);
    return;
  }
  ctx.save();
  ctx.globalCompositeOperation = step.erase ? 'destination-out' : 'source-over';
  ctx.fillStyle = ctx.strokeStyle = '#7c3aed';
  ctx.lineWidth = step.width;
  ctx.lineCap = ctx.lineJoin = 'round';
  if (from === 0) {
    ctx.beginPath();
    ctx.arc(...step.points[0], step.width / 2, 0, Math.PI * 2);
    ctx.fill();
  }
  for (let i = Math.max(1, from); i < step.points.length; i++) {
    ctx.beginPath();
    ctx.moveTo(...step.points[i - 1]);
    ctx.lineTo(...step.points[i]);
    ctx.stroke();
  }
  ctx.restore();
}

type MaskDialogProps = {
  open: boolean;
  picture: { id: string; name: string };
  initialPrompt?: string;
  submitting?: boolean;
  onClose: () => void;
  onSubmit: (maskBlob: Blob, prompt: string) => Promise<void>;
};

export function ImageMaskDialog({
  open,
  picture,
  initialPrompt = '',
  submitting,
  onClose,
  onSubmit,
}: MaskDialogProps) {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const overlay = useRef<CanvasRenderingContext2D | null>(null);
  const baseline = useRef<CanvasRenderingContext2D | null>(null);
  const steps = useRef<Step[]>([]);
  const active = useRef<{ pointer: number; stroke: Stroke } | null>(null);
  const [undoDepth, setUndoDepth] = useState(0);
  const [ready, setReady] = useState(false);
  const [erase, setErase] = useState(false);
  const [brush, setBrush] = useState(brushSizes[1]);
  const [prompt, setPrompt] = useState(initialPrompt);
  const [error, setError] = useState('');
  const [exporting, setExporting] = useState(false);
  const busy = exporting || submitting;

  function loadImage(image: HTMLImageElement) {
    const canvas = canvasRef.current!;
    const base = document.createElement('canvas');
    canvas.width = base.width = image.naturalWidth;
    canvas.height = base.height = image.naturalHeight;
    overlay.current = canvas.getContext('2d', { willReadFrequently: true });
    baseline.current = base.getContext('2d');
    steps.current = [];
    active.current = null;
    setUndoDepth(0);
    const loaded = !!overlay.current && !!baseline.current;
    setReady(loaded);
    setError(loaded ? '' : '浏览器无法创建涂抹画布');
  }

  function remember(step: Step) {
    // Flatten older strokes into one layer so undo keeps exactly the last 15 operations.
    if (steps.current.length === 15)
      drawStep(baseline.current!, steps.current.shift()!);
    steps.current.push(step);
    setUndoDepth(steps.current.length);
  }

  function undo() {
    active.current = null;
    steps.current.pop();
    const ctx = overlay.current!;
    drawStep(ctx, 'clear');
    ctx.drawImage(baseline.current!.canvas, 0, 0);
    for (const step of steps.current) drawStep(ctx, step);
    setUndoDepth(steps.current.length);
  }

  function point(event: PointerEvent<HTMLCanvasElement>): [number, number] {
    const canvas = event.currentTarget;
    const rect = canvas.getBoundingClientRect();
    return [
      ((event.clientX - rect.left) * canvas.width) / rect.width,
      ((event.clientY - rect.top) * canvas.height) / rect.height,
    ];
  }

  function start(event: PointerEvent<HTMLCanvasElement>) {
    if (
      !ready ||
      busy ||
      !event.isPrimary ||
      event.button !== 0 ||
      active.current
    )
      return;
    const canvas = event.currentTarget;
    const width =
      (brush.width * canvas.width) / canvas.getBoundingClientRect().width;
    const stroke = { points: [point(event)], width, erase };
    canvas.setPointerCapture(event.pointerId);
    active.current = { pointer: event.pointerId, stroke };
    remember(stroke);
    drawStep(overlay.current!, stroke);
    setError('');
  }

  function move(event: PointerEvent<HTMLCanvasElement>) {
    const drawing = active.current;
    if (drawing?.pointer !== event.pointerId) return;
    const { points } = drawing.stroke;
    const next = point(event);
    const from = points.length - 1;
    if (points[from][0] === next[0] && points[from][1] === next[1]) return;
    points.push(next);
    drawStep(overlay.current!, drawing.stroke, from + 1);
  }

  function finish(event: PointerEvent<HTMLCanvasElement>) {
    if (active.current?.pointer !== event.pointerId) return;
    if (event.type === 'pointerup') move(event);
    active.current = null;
  }

  async function submit() {
    const ctx = overlay.current;
    if (!ctx || busy || !prompt.trim()) return;
    setExporting(true);
    setError('');
    try {
      const output = document.createElement('canvas');
      output.width = ctx.canvas.width;
      output.height = ctx.canvas.height;
      const mask = output.getContext('2d');
      if (!mask) throw new Error('浏览器无法导出遮罩');
      let painted = false;
      for (let y = 0; y < output.height; y += 256) {
        const pixels = ctx.getImageData(
          0,
          y,
          output.width,
          Math.min(256, output.height - y),
        );
        for (let i = 0; i < pixels.data.length; i += 4) {
          const redraw = pixels.data[i + 3] >= 128;
          painted ||= redraw;
          pixels.data[i] = pixels.data[i + 1] = pixels.data[i + 2] = 0;
          pixels.data[i + 3] = redraw ? 0 : 255;
        }
        mask.putImageData(pixels, 0, y);
      }
      if (!painted) throw new Error('请先涂抹需要修改的区域');
      const blob = await new Promise<Blob>((resolve, reject) =>
        output.toBlob(
          (png) => (png ? resolve(png) : reject(new Error('PNG 遮罩导出失败'))),
          'image/png',
        ),
      );
      await onSubmit(blob, prompt.trim());
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setExporting(false);
    }
  }

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (!next && !busy) onClose();
      }}
    >
      <DialogContent
        className="max-h-[95dvh] gap-3 overflow-y-auto sm:max-w-3xl"
        showCloseButton={!busy}
      >
        <DialogHeader className="mb-0">
          <DialogTitle>局部重绘</DialogTitle>
          <DialogDescription className="truncate">
            {picture.name} · 涂抹需要修改的区域
          </DialogDescription>
        </DialogHeader>
        <div
          className="flex flex-wrap items-center gap-1.5"
          aria-label="涂抹工具"
        >
          <Button
            size="sm"
            variant={!erase ? 'primary' : 'outline'}
            aria-pressed={!erase}
            disabled={busy}
            onClick={() => setErase(false)}
          >
            <Brush />
            画笔
          </Button>
          <Button
            size="sm"
            variant={erase ? 'primary' : 'outline'}
            aria-pressed={erase}
            disabled={busy}
            onClick={() => setErase(true)}
          >
            <Eraser />
            橡皮擦
          </Button>
          <span className="ms-1 text-xs text-muted-foreground">粗细</span>
          {brushSizes.map((size) => (
            <Button
              key={size.label}
              size="sm"
              variant={size === brush ? 'secondary' : 'ghost'}
              aria-pressed={size === brush}
              disabled={busy}
              onClick={() => setBrush(size)}
            >
              {size.label}
            </Button>
          ))}
          <Button
            size="sm"
            variant="ghost"
            disabled={busy || !undoDepth}
            onClick={undo}
          >
            <Undo2 />
            撤销上一步
          </Button>
          <Button
            size="sm"
            variant="ghost"
            disabled={busy || !ready}
            onClick={() => {
              active.current = null;
              remember('clear');
              drawStep(overlay.current!, 'clear');
            }}
          >
            <Trash2 />
            清空选区
          </Button>
        </div>
        <div className="flex justify-center overflow-hidden rounded-lg bg-muted">
          <div className="relative min-w-0 max-w-full">
            <img
              src={`/i/${picture.id}`}
              alt={picture.name}
              draggable={false}
              className="block max-h-[45dvh] max-w-full select-none"
              onLoad={(event) => loadImage(event.currentTarget)}
              onError={() => {
                setReady(false);
                setError('原图加载失败');
              }}
            />
            <canvas
              ref={canvasRef}
              aria-label="涂抹选区"
              className="absolute inset-0 size-full touch-none cursor-crosshair opacity-55"
              onPointerDown={start}
              onPointerMove={move}
              onPointerUp={finish}
              onPointerCancel={finish}
              onLostPointerCapture={finish}
            />
          </div>
        </div>
        <Label htmlFor="ai-mask-prompt">局部修改要求</Label>
        <Textarea
          id="ai-mask-prompt"
          value={prompt}
          onChange={(event) => setPrompt(event.target.value)}
          maxLength={4000}
          disabled={busy}
          placeholder="描述涂抹区域要如何修改…"
        />
        {error && (
          <p role="alert" className="text-sm text-destructive">
            {error}
          </p>
        )}
        <DialogFooter className="pt-0">
          <Button variant="outline" disabled={busy} onClick={onClose}>
            取消
          </Button>
          <Button
            disabled={busy || !ready || !prompt.trim()}
            onClick={() => void submit()}
          >
            {busy ? '正在提交…' : '开始局部重绘'}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
