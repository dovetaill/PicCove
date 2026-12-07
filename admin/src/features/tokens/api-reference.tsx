import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardHeading,
  CardTitle,
} from '@/components/ui/card';
import { CopyCodeRow } from '@/components/setup-guide';

const image = '11111111-1111-4111-8111-111111111111';
const album = '22222222-2222-4222-8222-222222222222';

const endpoints = [
  {
    method: 'GET',
    path: '/tokens/me',
    scope: '任意有效令牌',
    purpose: '检查授权、配额余量与站点发布策略',
    response: {
      token: {
        name: '业务系统',
        scopes: ['images:upload'],
        rate_limit_per_min: 300,
      },
      account: { used_bytes: 0, quota_bytes: 1073741824 },
      site: { moderation_before_publish_active: false },
    },
  },
  {
    method: 'POST',
    path: '/images',
    scope: 'images:upload',
    purpose: '以 multipart 的 file 字段上传，按 SHA-256 去重',
    args: '-F "file=@photo.png"',
    response: {
      id: image,
      url: `https://media.example/i/${image}`,
      duplicate: true,
    },
  },
  {
    method: 'GET',
    path: '/images',
    scope: 'images:read',
    purpose: '分页读取本账号图库，支持 ?ids= 和 ?content_hash= 对账',
    query: `?ids=${image}`,
    response: { items: [{ id: image }], total: 1, has_more: false },
  },
  {
    method: 'POST',
    path: '/images/batch',
    scope: 'images:upload + albums:read',
    purpose: 'add_album 将图片归入相册，保留原相册关系',
    body: { action: 'add_album', ids: [image], album_id: album },
    response: { processed: 1, skipped: 0 },
  },
  {
    method: 'GET',
    path: '/albums',
    scope: 'albums:read',
    purpose: '列出本账号相册',
    response: [{ id: album, name: '博客配图', image_count: 0 }],
  },
  {
    method: 'POST',
    path: '/albums',
    scope: 'albums:create',
    purpose: '创建相册',
    body: { name: '博客配图' },
    response: { id: album, name: '博客配图', description: null },
  },
  {
    method: 'POST',
    path: '/images/{id}/trash',
    scope: 'images:trash',
    purpose: '移入回收站，默认保留 30 天，可由站点调整',
    response: null,
  },
];

const errors = [
  ['401', 'token_invalid', '令牌无效或已吊销'],
  ['401', 'token_expired', '令牌已过期'],
  ['403', 'insufficient_scope', '令牌缺少操作所需权限'],
  ['403', 'content_banned', '账号已被内容封禁'],
  ['400', 'quota_exceeded', '账号或存储位置配额不足'],
  ['429', 'rate_limited', '按 Retry-After 响应头给出的秒数等待'],
];

export function ApiReference() {
  const base = `${window.location.origin}/api/v1`;
  return (
    <Card>
      <CardHeader>
        <CardHeading>
          <CardTitle>REST 开放接口参考文档</CardTitle>
          <CardDescription>
            将令牌保存在环境变量 PICCOVE_TOKEN
            中。展开接口可复制请求和响应字段示例。
          </CardDescription>
        </CardHeading>
      </CardHeader>
      <CardContent className="space-y-5">
        <div className="overflow-x-auto">
          <table className="w-full text-left text-sm">
            <thead className="text-xs text-muted-foreground">
              <tr>
                <th className="p-2">接口与示例</th>
                <th className="p-2">所需权限</th>
                <th className="p-2">用途</th>
              </tr>
            </thead>
            <tbody>
              {endpoints.map(
                ({
                  method,
                  path,
                  scope,
                  purpose,
                  query,
                  args,
                  body,
                  response,
                }) => {
                  const url =
                    base + path.replace('{id}', image) + (query ?? '');
                  const data = body
                    ? ` -H 'Content-Type: application/json' -d '${JSON.stringify(body)}'`
                    : '';
                  const command = `curl -i -X ${method} "${url}" -H "Authorization: Bearer $PICCOVE_TOKEN"${data}${args ? ' ' + args : ''}`;
                  return (
                    <tr key={method + path} className="align-top border-t">
                      <td className="p-2">
                        <details>
                          <summary className="cursor-pointer font-mono text-xs leading-5">
                            {method} /api/v1{path}
                          </summary>
                          <div className="mt-2 space-y-2">
                            <CopyCodeRow
                              label="请求"
                              multiline
                              value={command}
                            />
                            <CopyCodeRow
                              label="响应示例"
                              multiline
                              value={
                                response === null
                                  ? 'HTTP 204 No Content'
                                  : JSON.stringify(response, null, 2)
                              }
                            />
                          </div>
                        </details>
                      </td>
                      <td className="p-2 font-mono text-xs">{scope}</td>
                      <td className="p-2">{purpose}</td>
                    </tr>
                  );
                },
              )}
            </tbody>
          </table>
        </div>
        <div>
          <h3 className="mb-2 text-sm font-medium">状态码与机器错误码</h3>
          <p className="mb-2 text-xs text-muted-foreground">
            查询和重复上传返回 200，新建资源返回 201，移入回收站返回
            204。错误响应含 error 字段，客户端可按 code 处理下列情况。
          </p>
          <dl className="grid gap-1 text-xs">
            {errors.map(([status, code, reason]) => (
              <div key={code} className="flex flex-wrap gap-x-3">
                <dt className="font-mono">
                  {status} · {code}
                </dt>
                <dd>{reason}</dd>
              </div>
            ))}
          </dl>
        </div>
      </CardContent>
    </Card>
  );
}
