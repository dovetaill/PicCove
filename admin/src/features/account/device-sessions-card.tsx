import { useEffect, useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import {
  Copy,
  Download,
  ExternalLink,
  Laptop,
  LogOut,
  QrCode,
  RefreshCw,
  Smartphone,
  Trash2,
} from 'lucide-react';
import { QRCodeSVG } from 'qrcode.react';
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
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardHeading,
  CardTitle,
} from '@/components/ui/card';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import {
  api,
  errorMessage,
  type DevicePairTicket,
  type SessionItem,
} from '@/lib/api';
import { copyTextToClipboard } from '@/lib/image-actions';
import { formatShortDate } from '@/lib/utils';

const ANDROID_RELEASE_URL = 'https://github.com/wocaimegaga/PicCove/releases/latest';

export function DeviceSessionsCard({ userId }: { userId: string }) {
  const client = useQueryClient();
  const [pairOpen, setPairOpen] = useState(false);
  const [ticket, setTicket] = useState<DevicePairTicket | null>(null);
  const [nowMs, setNowMs] = useState(() => Date.now());
  const [revokeOthersOpen, setRevokeOthersOpen] = useState(false);

  const sessionsQuery = useQuery({
    queryKey: ['my-sessions', userId],
    queryFn: () => api<SessionItem[]>('/me/sessions'),
    enabled: !!userId,
    retry: false,
  });

  const createPair = useMutation({
    mutationFn: () => api<DevicePairTicket>('/me/device-pair', 'POST', {}),
    onSuccess: (data) => {
      setTicket(data);
      setNowMs(Date.now());
    },
    onError: (err) => toast.error(errorMessage(err)),
  });

  const revokeOne = useMutation({
    mutationFn: (sessionId: string) => api<void>(`/me/sessions/${sessionId}`, 'DELETE'),
    onSuccess: async () => {
      await client.invalidateQueries({ queryKey: ['my-sessions', userId] });
      toast.success('该设备会话已下线');
    },
    onError: (err) => toast.error(errorMessage(err)),
  });

  const revokeOthers = useMutation({
    mutationFn: () => api<{ revoked: number }>('/me/sessions/revoke-others', 'POST', {}),
    onSuccess: async (res) => {
      setRevokeOthersOpen(false);
      await client.invalidateQueries({ queryKey: ['my-sessions', userId] });
      toast.success(`已退出其余 ${res.revoked} 台登录设备`);
    },
    onError: (err) => toast.error(errorMessage(err)),
  });

  useEffect(() => {
    if (!pairOpen || !ticket) return;
    const timer = window.setInterval(() => setNowMs(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [pairOpen, ticket]);

  const remainingSeconds = ticket
    ? Math.max(0, Math.ceil((Date.parse(ticket.expires_at) - nowMs) / 1000))
    : 0;

  const sessions = sessionsQuery.data ?? [];
  const otherCount = sessions.filter((s) => !s.is_current).length;
  const serverOrigin =
    typeof window !== 'undefined' ? window.location.origin : '';

  return (
    <>
      <Card>
        <CardHeader>
          <CardHeading>
            <CardTitle className="flex items-center gap-2">
              登录设备与移动端连接
              {sessions.length > 0 && (
                <Badge size="xs" variant="secondary" appearance="light">
                  {sessions.length} 台在线
                </Badge>
              )}
            </CardTitle>
            <CardDescription>
              使用图湾 Android 客户端扫码 3 秒免输密码与二步验证连接当前服务器，并随时审计或踢出在线会话
            </CardDescription>
          </CardHeading>
          <div className="flex flex-wrap items-center gap-2">
            <Button size="sm" variant="outline" asChild>
              <a href={ANDROID_RELEASE_URL} target="_blank" rel="noreferrer">
                <Download className="size-3.5" />
                下载 Android 客户端
                <ExternalLink className="size-3 opacity-70" />
              </a>
            </Button>
            {otherCount > 0 && (
              <Button
                type="button"
                size="sm"
                variant="outline"
                className="text-destructive hover:text-destructive"
                onClick={() => setRevokeOthersOpen(true)}
              >
                <LogOut className="size-3.5" />
                踢出其他设备（{otherCount}）
              </Button>
            )}
            <Button
              type="button"
              size="sm"
              variant="primary"
              onClick={() => {
                setPairOpen(true);
                createPair.mutate();
              }}
            >
              <QrCode className="size-3.5" />
              手机扫码连接
            </Button>
          </div>
        </CardHeader>
        <CardContent>
          {sessionsQuery.isPending ? (
            <p className="py-4 text-center text-xs text-muted-foreground" role="status">
              正在加载在线登录设备…
            </p>
          ) : sessionsQuery.isError ? (
            <div className="py-4 text-center space-y-2" role="alert">
              <p className="text-xs text-muted-foreground">
                暂时无法读取会话列表：{errorMessage(sessionsQuery.error)}
              </p>
              <Button
                type="button"
                size="sm"
                variant="outline"
                onClick={() => void sessionsQuery.refetch()}
              >
                重试
              </Button>
            </div>
          ) : sessions.length === 0 ? (
            <p className="py-4 text-center text-xs text-muted-foreground">
              暂无活跃设备记录
            </p>
          ) : (
            <div className="divide-y divide-border -my-2">
              {sessions.map((item) => {
                const Icon = item.kind === 'device' ? Smartphone : Laptop;
                return (
                  <div
                    key={item.id}
                    className="flex flex-wrap items-center justify-between gap-3 py-3"
                  >
                    <div className="flex items-start gap-3 min-w-0">
                      <span className="flex size-8.5 shrink-0 items-center justify-center rounded-lg bg-muted text-secondary-foreground mt-0.5">
                        <Icon className="size-4" />
                      </span>
                      <div className="space-y-0.5 min-w-0">
                        <div className="flex flex-wrap items-center gap-2">
                          <span className="text-sm font-medium text-mono truncate">
                            {item.device_name}
                          </span>
                          <Badge
                            size="xs"
                            appearance="light"
                            variant={item.kind === 'device' ? 'info' : 'secondary'}
                          >
                            {item.kind === 'device' ? '移动端会话' : 'Web 浏览器'}
                          </Badge>
                          {item.is_current && (
                            <Badge size="xs" variant="success" appearance="light">
                              当前设备
                            </Badge>
                          )}
                        </div>
                        <p className="text-xs text-muted-foreground tabular-nums">
                          最近活跃 {formatShortDate(item.last_used_at)} · 登录于{' '}
                          {formatShortDate(item.created_at)} · 有效至{' '}
                          {formatShortDate(item.expires_at)}
                        </p>
                      </div>
                    </div>
                    {!item.is_current && (
                      <Button
                        type="button"
                        size="sm"
                        variant="ghost"
                        disabled={revokeOne.isPending}
                        className="text-destructive hover:text-destructive"
                        onClick={() => revokeOne.mutate(item.id)}
                      >
                        <Trash2 className="size-3.5" />
                        下线
                      </Button>
                    )}
                  </div>
                );
              })}
            </div>
          )}
        </CardContent>
      </Card>

      <Dialog
        open={pairOpen}
        onOpenChange={(open) => {
          setPairOpen(open);
          if (!open) setTicket(null);
        }}
      >
        <DialogContent className="sm:max-w-[430px]">
          <DialogHeader>
            <DialogTitle>手机扫码配对连接</DialogTitle>
            <DialogDescription>
              打开图湾 Android 客户端点击「扫码极速配对」，自动填入服务器地址并完成登录（一次性有效，90 秒自动作废）
            </DialogDescription>
          </DialogHeader>

          {createPair.isPending ? (
            <div className="py-10 text-center text-sm text-muted-foreground" role="status">
              正在生成一次性安全配对码…
            </div>
          ) : createPair.isError ? (
            <div className="py-6 text-center space-y-3" role="alert">
              <p className="text-sm text-destructive">
                {errorMessage(createPair.error)}
              </p>
              <Button
                type="button"
                size="sm"
                variant="outline"
                onClick={() => createPair.mutate()}
              >
                重新生成
              </Button>
            </div>
          ) : ticket ? (
            <div className="space-y-4">
              <div className="flex flex-col items-center gap-3 rounded-xl border border-border bg-muted/30 p-4">
                <div
                  className={
                    remainingSeconds > 0
                      ? 'rounded-xl border border-border bg-white p-3.5 shadow-2xs'
                      : 'rounded-xl border border-border bg-white p-3.5 opacity-25 grayscale'
                  }
                >
                  <QRCodeSVG
                    value={ticket.qr_uri}
                    size={200}
                    level="M"
                    marginSize={2}
                    title="移动端配对二维码"
                  />
                </div>
                <div className="flex items-center gap-2 text-xs">
                  {remainingSeconds > 0 ? (
                    <Badge variant="success" appearance="light" size="sm">
                      剩余 {remainingSeconds} 秒有效 · 扫完即焚
                    </Badge>
                  ) : (
                    <Badge variant="warning" appearance="light" size="sm">
                      配对码已过期
                    </Badge>
                  )}
                  <Button
                    type="button"
                    size="sm"
                    variant="ghost"
                    className="h-6 px-2 text-xs"
                    onClick={() => createPair.mutate()}
                  >
                    <RefreshCw className="size-3" />
                    刷新二维码
                  </Button>
                </div>
              </div>

              <div className="rounded-xl border border-border bg-card p-3 space-y-2 text-xs">
                <div className="flex items-center justify-between gap-2">
                  <span className="text-muted-foreground shrink-0">服务器地址</span>
                  <code className="font-mono truncate select-all">{serverOrigin}</code>
                  <Button
                    type="button"
                    size="sm"
                    variant="ghost"
                    className="h-6 px-2 text-xs shrink-0"
                    onClick={() =>
                      void copyTextToClipboard(serverOrigin, '服务器地址已复制')
                    }
                  >
                    <Copy className="size-3" />
                    复制
                  </Button>
                </div>
                {remainingSeconds > 0 && (
                  <div className="flex items-center justify-between gap-2">
                    <span className="text-muted-foreground shrink-0">一次性配对码</span>
                    <code className="font-mono truncate select-all">
                      {ticket.pair_code}
                    </code>
                    <Button
                      type="button"
                      size="sm"
                      variant="ghost"
                      className="h-6 px-2 text-xs shrink-0"
                      onClick={() =>
                        void copyTextToClipboard(ticket.pair_code, '一次性配对码已复制')
                      }
                    >
                      <Copy className="size-3" />
                      复制
                    </Button>
                  </div>
                )}
              </div>
            </div>
          ) : null}

          <DialogFooter>
            <Button
              type="button"
              variant="outline"
              onClick={() => {
                setPairOpen(false);
                void sessionsQuery.refetch();
              }}
            >
              完成
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      <AlertDialog open={revokeOthersOpen} onOpenChange={setRevokeOthersOpen}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>踢出其余 {otherCount} 台登录设备？</AlertDialogTitle>
            <AlertDialogDescription>
              除当前浏览器外的其他电脑浏览器与手机客户端会话都将立即失效，需重新验证登录。
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel disabled={revokeOthers.isPending}>取消</AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              disabled={revokeOthers.isPending}
              onClick={(e) => {
                e.preventDefault();
                revokeOthers.mutate();
              }}
            >
              {revokeOthers.isPending ? '正在处理…' : '确认踢出其他设备'}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  );
}
