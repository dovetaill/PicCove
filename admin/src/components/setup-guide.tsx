import { useEffect, useRef, useState, type ReactNode } from 'react';
import {
  Check,
  ChevronLeft,
  ChevronRight,
  Copy,
  ExternalLink,
} from 'lucide-react';
import { Badge } from '@/components/ui/badge';
import { Button, buttonVariants } from '@/components/ui/button';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import { copyTextToClipboard } from '@/lib/image-actions';
import { cn } from '@/lib/utils';

export type GuideStepItem = {
  id: number;
  shortTitle: string;
  done?: boolean;
};

export function ExternalConsoleLink({
  href,
  children,
  variant = 'outline',
  className,
}: {
  href: string;
  children: ReactNode;
  variant?: 'outline' | 'primary' | 'ghost';
  className?: string;
}) {
  return (
    <a
      href={href}
      target="_blank"
      rel="noopener noreferrer"
      className={cn(buttonVariants({ variant, size: 'sm' }), className)}
    >
      {children}
      <ExternalLink className="size-3.5" aria-hidden="true" />
    </a>
  );
}

export function CopyCodeRow({
  label,
  value,
  placeholder = '尚未就绪',
  hint,
  toastLabel = '内容已复制',
  multiline = false,
  className,
}: {
  label?: string;
  value?: string | null;
  placeholder?: string;
  hint?: string;
  toastLabel?: string;
  multiline?: boolean;
  className?: string;
}) {
  const [copied, setCopied] = useState(false);
  const timerRef = useRef<number | null>(null);

  useEffect(
    () => () => {
      if (timerRef.current !== null) window.clearTimeout(timerRef.current);
    },
    [],
  );

  async function handleCopy() {
    if (!value) return;
    const ok = await copyTextToClipboard(value, toastLabel);
    if (!ok) return;
    setCopied(true);
    if (timerRef.current !== null) window.clearTimeout(timerRef.current);
    timerRef.current = window.setTimeout(() => setCopied(false), 2000);
  }

  return (
    <div className={cn('min-w-0 space-y-1.5', className)}>
      {(label || hint) && (
        <div className="flex flex-wrap items-center justify-between gap-1.5">
          {label && (
            <span className="text-xs font-medium text-foreground">{label}</span>
          )}
          {hint && (
            <span className="text-[11px] text-muted-foreground">{hint}</span>
          )}
        </div>
      )}
      <div
        className={cn(
          'flex gap-2 rounded-lg border border-border bg-muted/35 px-3 py-2 min-w-0',
          multiline ? 'flex-col sm:flex-row sm:items-start' : 'items-center',
        )}
      >
        {multiline ? (
          <pre className="min-w-0 flex-1 overflow-x-auto whitespace-pre-wrap break-all font-mono text-xs leading-relaxed text-foreground select-all">
            {value || placeholder}
          </pre>
        ) : (
          <code
            className={cn(
              'min-w-0 flex-1 break-all font-mono text-xs select-all',
              value ? 'text-foreground' : 'text-muted-foreground',
            )}
          >
            {value || placeholder}
          </code>
        )}
        {value ? (
          <Button
            type="button"
            variant="outline"
            size="sm"
            className="h-7 shrink-0 px-2.5 text-xs self-end sm:self-auto"
            onClick={() => void handleCopy()}
          >
            {copied ? (
              <Check className="size-3.5 text-emerald-600 dark:text-emerald-400" />
            ) : (
              <Copy className="size-3.5" />
            )}
            {copied ? '已复制' : '复制'}
          </Button>
        ) : null}
      </div>
    </div>
  );
}

export function ConsoleMockCard({
  title,
  badge = '界面位置示意',
  children,
  className,
}: {
  title: string;
  badge?: string;
  children: ReactNode;
  className?: string;
}) {
  return (
    <div
      className={cn(
        'min-w-0 space-y-3 rounded-xl border border-border bg-muted/25 p-3.5 sm:p-4',
        className,
      )}
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <span className="text-xs font-semibold text-foreground">{title}</span>
        <Badge variant="secondary" appearance="light" size="sm">
          {badge}
        </Badge>
      </div>
      <div className="min-w-0 overflow-hidden rounded-lg border border-border bg-card text-xs shadow-2xs">
        {children}
      </div>
    </div>
  );
}

export function SetupGuideDialog({
  open,
  onOpenChange,
  title,
  description,
  steps,
  step = 1,
  onStepChange,
  footerHint,
  size = 'xl',
  children,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  description?: string;
  steps?: GuideStepItem[];
  step?: number;
  onStepChange?: (next: number) => void;
  footerHint?: string;
  size?: 'md' | 'lg' | 'xl';
  children: ReactNode;
}) {
  const bodyRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLElement | null>(null);
  const hasSteps = Boolean(steps && steps.length > 1 && onStepChange);
  const total = steps?.length ?? 1;

  useEffect(() => {
    if (open && document.activeElement instanceof HTMLElement) {
      triggerRef.current = document.activeElement;
    }
  }, [open]);

  useEffect(() => {
    if (open) {
      bodyRef.current?.scrollTo({ top: 0 });
    }
  }, [open, step]);

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent
        onCloseAutoFocus={(event) => {
          if (triggerRef.current && document.contains(triggerRef.current)) {
            event.preventDefault();
            triggerRef.current.focus();
          }
        }}
        className={cn(
          'max-h-[calc(100dvh-1.5rem)] flex flex-col p-5 sm:p-6',
          size === 'xl'
            ? 'sm:max-w-4xl'
            : size === 'lg'
              ? 'sm:max-w-2xl'
              : 'sm:max-w-xl',
        )}
      >
        <DialogHeader className="mb-3 shrink-0">
          <DialogTitle className="text-base sm:text-lg leading-snug">
            {title}
          </DialogTitle>
          {description && (
            <DialogDescription className="text-xs sm:text-sm leading-relaxed">
              {description}
            </DialogDescription>
          )}
        </DialogHeader>

        {hasSteps && steps && (
          <nav
            aria-label={`${title}步骤`}
            className={cn(
              'mb-3 grid shrink-0 gap-2',
              steps.length <= 3
                ? 'grid-cols-1 sm:grid-cols-3'
                : steps.length === 4
                  ? 'grid-cols-2 sm:grid-cols-4'
                  : 'grid-cols-2 sm:grid-cols-5',
            )}
          >
            {steps.map((item) => {
              const active = step === item.id;
              return (
                <button
                  key={item.id}
                  type="button"
                  aria-current={active ? 'step' : undefined}
                  onClick={() => onStepChange?.(item.id)}
                  className={cn(
                    'cursor-pointer flex min-w-0 items-center gap-2 rounded-xl border px-2.5 py-2 text-start text-xs transition-colors',
                    active
                      ? 'border-primary bg-primary/8 font-semibold text-primary ring-1 ring-primary/20 dark:bg-primary/15'
                      : 'border-border bg-muted/25 text-secondary-foreground hover:bg-accent hover:text-foreground',
                  )}
                >
                  <span
                    className={cn(
                      'grid size-5 shrink-0 place-items-center rounded-full text-[11px] font-semibold',
                      active
                        ? 'bg-primary text-primary-foreground'
                        : item.done
                          ? 'bg-emerald-500/15 text-emerald-600 dark:text-emerald-400'
                          : 'bg-muted text-muted-foreground',
                    )}
                  >
                    {item.done && !active ? (
                      <Check className="size-3" aria-hidden="true" />
                    ) : (
                      item.id
                    )}
                  </span>
                  <span className="min-w-0 leading-tight break-words">
                    {item.shortTitle}
                  </span>
                </button>
              );
            })}
          </nav>
        )}

        <div
          ref={bodyRef}
          className="min-h-0 flex-1 overflow-y-auto pe-1 space-y-4 text-xs"
        >
          {children}
        </div>

        <DialogFooter className="mt-2 shrink-0 border-t border-border pt-3.5 sm:justify-between sm:items-center">
          <span className="text-xs text-muted-foreground">
            {hasSteps
              ? `步骤 ${step} / ${total}${footerHint ? ` · ${footerHint}` : ''}`
              : footerHint || '配置说明仅供参考，您的密钥仅加密保存在当前服务器'}
          </span>
          <div className="flex flex-wrap items-center justify-end gap-2">
            {hasSteps && step > 1 && (
              <Button
                type="button"
                variant="outline"
                size="sm"
                onClick={() => onStepChange?.(step - 1)}
              >
                <ChevronLeft className="size-3.5" />
                上一步
              </Button>
            )}
            {hasSteps && step < total ? (
              <Button
                type="button"
                size="sm"
                onClick={() => onStepChange?.(step + 1)}
              >
                下一步
                <ChevronRight className="size-3.5" />
              </Button>
            ) : (
              <Button
                type="button"
                variant={hasSteps ? 'primary' : 'outline'}
                size="sm"
                onClick={() => onOpenChange(false)}
              >
                {hasSteps ? '完成并关闭' : '关闭'}
              </Button>
            )}
          </div>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
