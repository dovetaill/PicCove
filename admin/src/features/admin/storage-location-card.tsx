import {
  size,
  STORAGE_CATEGORIES,
  STORAGE_TYPES,
  storageTemplate,
  type StorageLocation,
} from '@/lib/api';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Progress } from '@/components/ui/progress';

function summary(loc: StorageLocation) {
  const c = loc.config;
  switch (loc.kind) {
    case 'local':
      if (loc.host_path) return `宿主机 ${loc.host_path}（容器 ${loc.path}）`;
      if (loc.backing_kind === 'docker_volume') return `Docker 命名卷 · 容器 ${loc.path}`;
      return loc.path;
    case 'ftp':
    case 'sftp': {
      const port =
        c.port ?? storageTemplate(loc.kind, loc.provider).defaults.port;
      const host = String(c.host);
      return `${host.includes(':') && !host.startsWith('[') ? `[${host}]` : host}:${port}/${String(c.root_path || '').replace(/^\/+/, '')}`;
    }
    case 'webdav':
    case 'openlist':
      return `${String(c.base_url).replace(/\/+$/, '')}/${String(c.mount_path || '').replace(/^\/+/, '')}`;
    case 's3':
      return `${c.bucket} @ ${c.endpoint}`;
    case 'gdrive':
      return String(
        c.account_id || c.drive_id || c.root_folder_id || '我的云端硬盘',
      );
    case 'onedrive':
      return String(
        c.account_label || c.drive_id || c.root_path || '我的 OneDrive',
      );
  }
}
const HEALTH = {
  ok: '健康',
  error: '连接异常',
  untested: '尚未探测',
  auth_expired: '授权已过期',
};

export function StorageLocationCard({
  loc,
  busy,
  probe,
  edit,
  reauth,
  select,
  remove,
}: {
  loc: StorageLocation;
  busy: boolean;
  probe: () => void;
  edit: () => void;
  reauth?: () => void;
  select: () => void;
  remove: () => void;
}) {
  const kind = loc.kind;
  const meta = STORAGE_TYPES[kind];
  const protocol = storageTemplate(kind, loc.provider).label;
  const category = STORAGE_CATEGORIES[meta.category];
  const health = loc.error
    ? loc.health_status === 'auth_expired'
      ? 'auth_expired'
      : 'error'
    : (loc.health_status ?? 'untested');
  const isCloud = kind === 'gdrive' || kind === 'onedrive';

  return (
    <article className="min-w-0 space-y-3 rounded-xl border p-4">
      <div className="flex items-start gap-2">
        <meta.icon className="mt-0.5 size-4 shrink-0" />
        <h3 className="min-w-0 break-all text-sm font-semibold">
          {loc.name || loc.path}
        </h3>
      </div>
      <div className="flex flex-wrap gap-1.5">
        <Badge variant="secondary">{category}</Badge>
        {category !== protocol && <Badge variant="secondary">{protocol}</Badge>}
        {loc.default && <Badge variant="primary">默认存储</Badge>}
        {loc.allow_user_select && <Badge variant="info">用户可选</Badge>}
        {loc.enabled === false && <Badge variant="secondary">已停用</Badge>}
        <Badge
          variant={
            health === 'ok'
              ? 'success'
              : health === 'untested'
                ? 'secondary'
                : 'warning'
          }
        >
          {HEALTH[health]}
          {loc.last_latency_ms != null && ` · ${loc.last_latency_ms} ms`}
        </Badge>
      </div>
      <p className="break-all font-mono text-xs text-muted-foreground">
        {summary(loc)}
      </p>
      <dl className="grid grid-cols-3 gap-2 text-xs">
        <div>
          <dt>托管文件数</dt>
          <dd>{loc.count}</dd>
        </div>
        <div>
          <dt>已占空间</dt>
          <dd>{size(loc.used_bytes)}</dd>
        </div>
        <div>
          <dt>可用空间</dt>
          <dd>
            {loc.available_bytes != null
              ? size(loc.available_bytes)
              : loc.max_bytes
                ? size(Math.max(0, loc.max_bytes - loc.used_bytes)) +
                  '（软配额）'
                : '容量未上报'}
          </dd>
        </div>
      </dl>
      {kind === 'local' && loc.backing_kind === 'docker_volume' &&
        loc.available_bytes != null && loc.available_bytes < 30 * 1024 ** 3 && (
          <p className="text-xs text-muted-foreground">
            当前默认存储位于系统盘 Docker 卷；如宿主机挂载了大容量数据盘，可在服务器执行 <code>sudo piccovectl config --data-dir /数据盘路径/piccove/storage</code> 在线切换。
          </p>
        )}
      {loc.max_bytes ? (
        <div className="space-y-1 text-xs">
          <p>
            软配额 {size(loc.used_bytes)} / {size(loc.max_bytes)}
          </p>
          <Progress
            value={Math.min(100, (100 * loc.used_bytes) / loc.max_bytes)}
          />
        </div>
      ) : (
        <p className="text-xs text-muted-foreground">无软配额限制</p>
      )}
      {loc.error && (
        <p role="alert" className="break-all text-xs text-destructive">
          {loc.error}
        </p>
      )}
      {health === 'auth_expired' && isCloud && (
        <p className="text-xs text-amber-800 dark:text-amber-300 bg-amber-500/10 border border-amber-500/25 rounded-lg px-2.5 py-1.5 leading-relaxed">
          {kind === 'gdrive'
            ? '云盘刷新令牌已失效（若每 7 天掉线一次，请点击「重新授权与排错」按第 2 步发布为正式版）。'
            : 'OneDrive 刷新令牌或客户端密码已过期，请点击「重新授权与排错」使用原账号更新授权。'}
        </p>
      )}
      <div className="flex flex-wrap gap-2">
        {health === 'auth_expired' && reauth && (
          <Button size="sm" variant="primary" disabled={busy} onClick={reauth}>
            {isCloud ? '重新授权与排错' : '更新凭据'}
          </Button>
        )}
        <Button size="sm" variant="outline" disabled={busy} onClick={probe}>
          测试连接
        </Button>
        <Button size="sm" variant="outline" disabled={busy} onClick={edit}>
          编辑
        </Button>
        {!loc.default && (
          <Button
            size="sm"
            variant="outline"
            disabled={busy || loc.enabled === false}
            onClick={select}
          >
            设为默认
          </Button>
        )}
        {!loc.default && loc.count === 0 && (
          <Button
            size="sm"
            variant="destructive"
            disabled={busy}
            onClick={remove}
          >
            移除
          </Button>
        )}
      </div>
    </article>
  );
}
