import assert from 'node:assert/strict';
import { decode, encode } from '../admin/src/lib/passkey';
import {
  buildAlbumTreeOptions,
  getAlbumBreadcrumbs,
  getMaxSubtreeDepth,
} from '../admin/src/lib/albums-tree';
import {
  api, ApiError, canUseAiReference, formatDuration, GiB, imageLink, isVideoFile, latestPictures, limitSize,
  mediaAccept, mediaLimits, MEDIA_PRESETS, MiB, sharingProblem, size, STORAGE_TYPES, TOKEN_PRESETS, tokenExpired, type Picture,
} from '../admin/src/lib/api';
import { buildSidebarMenu } from '../admin/src/components/layout/menu-config';
import {
  inspectOAuthRedirectUri,
  looksLikeUuidSecretId,
  OAUTH_ERROR_DETAILS,
  parseGoogleClientJson,
} from '../admin/src/features/admin/storage-oauth-helpers';
const picture = {
  url: 'https://img.example/i/id',
  thumbnail_url: 'https://img.example/api/v1/images/id/thumbnail',
  original_name: 'a[1] <"&>\nphoto',
} as Picture;
assert.deepEqual(TOKEN_PRESETS.upload, ['images:upload']);
assert.deepEqual(TOKEN_PRESETS.spiderflow, ['images:upload', 'images:read', 'images:trash', 'albums:read', 'albums:create']);
const expiry = '2026-12-01T10:00:00Z';
assert.equal(tokenExpired(null), false);
assert.equal(tokenExpired(expiry, Date.parse(expiry) - 1), false);
assert.equal(tokenExpired(expiry, Date.parse(expiry)), true);
for (const admin of [false, true]) {
  const menu = buildSidebarMenu(admin);
  assert.equal(menu[menu.findIndex(item => item.path === '/app/account') + 1].path, '/app/tokens');
}
assert.equal(formatDuration(0), '00:00');
assert.equal(formatDuration(84999), '01:24');
assert.equal(formatDuration(3601000), '1:00:01');
assert.equal(formatDuration(), '');
assert.equal(formatDuration(-1), '');
assert.equal(isVideoFile({ name: 'phone.MOV', type: '' }), true);
assert.equal(isVideoFile({ name: 'frame.jpeg', type: 'image/jpeg' }), false);
assert(!mediaAccept(false).includes('video/'));
assert(mediaAccept(true).includes('video/mp4,video/webm,video/quicktime,.mp4,.webm,.mov'));
assert.equal(canUseAiReference({ ...picture, user_id: 'u' }, 'u'), true);
assert.equal(canUseAiReference({ ...picture, user_id: 'u', media_kind: 'video' }, 'u'), false);
assert.equal(STORAGE_TYPES.openlist.category, 'remote_server');
assert.equal(STORAGE_TYPES.s3.templates.cloudflare_r2.defaults.region, 'auto');
assert.equal(STORAGE_TYPES.ftp.templates.ftps_implicit.defaults.port, 990);
assert.deepEqual(MEDIA_PRESETS.map(p => [p.image, p.video]), [[10, 100], [25, 500], [50, 2048], [100, 10240]]);
assert.equal(mediaLimits({ registration_open: false, contact_url: null }).imageBytes, 10 * MiB);
assert.equal(limitSize(2 * GiB), '2 GiB');
assert.equal(imageLink(picture, 'url'), picture.url);
const imported = { ...picture, legacy_key: 'thumb/nc.jpg', legacy_url: 'https://img.example/thumb/nc.jpg' };
assert.equal(imageLink(imported, 'legacy'), imported.legacy_url);
assert.equal(imageLink(imported, 'url'), picture.url);
assert.equal(imageLink(picture, 'legacy'), picture.url);
assert.equal(
  imageLink(picture, 'markdown'),
  '![a\\[1\\] <"&> photo](https://img.example/i/id)',
);
assert.equal(
  imageLink(picture, 'html'),
  '<img src="https://img.example/i/id" alt="a[1] &lt;&quot;&amp;&gt;\nphoto" />',
);
assert.equal(imageLink(picture, 'bbcode'), '[img]https://img.example/i/id[/img]');
assert.equal(
  imageLink(picture, 'bbcode-thumbnail'),
  '[url=https://img.example/i/id][img]https://img.example/api/v1/images/id/thumbnail[/img][/url]',
);
assert.equal(
  imageLink({ ...picture, url: 'https://img.example/[x]', thumbnail_url: 'https://img.example/[t]' }, 'bbcode-thumbnail'),
  '[url=https://img.example/%5Bx%5D][img]https://img.example/%5Bt%5D[/img][/url]',
);

const sampleAlbums = [
  { id: 'r1', name: '博客素材', description: null, parent_id: null },
  { id: 'c1', name: '2026教程', description: null, parent_id: 'r1' },
  { id: 'g1', name: 'Docker篇', description: null, parent_id: 'c1' },
];
assert.deepEqual(
  getAlbumBreadcrumbs(sampleAlbums, 'g1').map((a) => a.name),
  ['博客素材', '2026教程', 'Docker篇'],
);
assert.equal(getMaxSubtreeDepth(sampleAlbums, 'r1'), 3);
assert.deepEqual(
  buildAlbumTreeOptions(sampleAlbums, 'c1').map((o) => o.pathLabel),
  ['博客素材'],
);
assert.equal(imageLink(picture, 'markdown-thumbnail'), `[${imageLink({ ...picture, url: picture.thumbnail_url }, 'markdown')}](${picture.url})`);
assert.equal(imageLink(picture, 'html-thumbnail'), `<a href="${picture.url}">${imageLink({ ...picture, url: picture.thumbnail_url }, 'html')}</a>`);
assert.equal(imageLink({ ...picture, thumbnail_url: '' }, 'markdown-thumbnail'), `[${imageLink(picture, 'markdown')}](${picture.url})`);
const special = { ...picture, url: 'https://img.example/a(b) c', thumbnail_url: 'https://img.example/t(x)' };
assert.ok(imageLink(special, 'markdown-thumbnail').includes('https://img.example/t%28x%29'));
assert.ok(imageLink(special, 'markdown-thumbnail').endsWith('(https://img.example/a%28b%29%20c)'));
assert.equal(imageLink({ ...picture, url: 'https://img.example/[x]' }, 'bbcode'), '[img]https://img.example/%5Bx%5D[/img]');
assert.ok(imageLink({ ...picture, url: 'https://img.example/?x="&y=1' }, 'html-thumbnail').startsWith('<a href="https://img.example/?x=&quot;&amp;y=1">'));
const videoItem = {
  ...picture,
  media_kind: 'video',
  original_name: 'family.mp4',
  url: 'https://img.example/i/vid.mp4',
  thumbnail_url: 'https://img.example/api/v1/images/vid/thumbnail',
} as Picture;
assert.equal(
  imageLink(videoItem, 'html'),
  '<video controls preload="metadata" poster="https://img.example/api/v1/images/vid/thumbnail" src="https://img.example/i/vid.mp4"></video>',
);
assert.equal(
  imageLink(videoItem, 'markdown'),
  '[▶ family.mp4](https://img.example/i/vid.mp4)',
);
assert.equal(
  imageLink(videoItem, 'bbcode'),
  '[url=https://img.example/i/vid.mp4]family.mp4[/url]',
);
assert(mediaAccept(false).includes('.avif') && mediaAccept(false).includes('.heic'));
assert.equal(size(1073741824), '1.00 GiB');
const publicPicture = { ...picture, is_public: true, deleted_at: null };
for (const status of ['unreviewed', 'exempt', 'pending', 'running', 'passed', 'failed']) {
  assert.equal(sharingProblem({ ...publicPicture, moderation_status: status, moderation_hold: false }), null);
}
for (const status of ['blocked', 'review']) {
  assert.match(sharingProblem({ ...publicPicture, moderation_status: status })!, /审核限制/);
}
for (const status of ['pending', 'running', 'failed']) {
  assert.match(sharingProblem({ ...publicPicture, moderation_status: status, moderation_hold: true })!, /尚未通过审核/);
}
assert.equal(sharingProblem({ ...publicPicture, moderation_status: 'passed', moderation_hold: true }), null);
assert.match(sharingProblem({ ...publicPicture, is_public: false })!, /私有/);
assert.match(sharingProblem({ ...publicPicture, deleted_at: '2026-11-05' })!, /已删除/);
let options: RequestInit | undefined;
globalThis.fetch = async (_url, init) => {
  options = init;
  return new Response(null, { status: 201 });
};
assert.equal(
  await api('/admin/users', 'POST', { username: 'alice' }),
  undefined,
);
assert.equal(options?.credentials, 'same-origin');
assert.equal(options?.body, '{"username":"alice"}');
globalThis.fetch = async () =>
  new Response('{"error":"注册暂未开放"}', {
    status: 403,
    headers: { 'Content-Type': 'application/json' },
  });
await assert.rejects(api('/auth/register', 'POST', {}), /注册暂未开放/);
globalThis.fetch = async (url) => {
  assert.equal(url, '/api/v1/tokens/me');
  return Response.json({ error: 'API 令牌无效或已吊销', code: 'token_invalid' }, { status: 401 });
};
await assert.rejects(api('/tokens/me'), (error: unknown) =>
  error instanceof ApiError && error.status === 401 && error.message === 'API 令牌无效或已吊销');
globalThis.fetch = async () =>
  new Response('{"registration_open":false}', {
    headers: { 'Content-Type': 'application/json' },
  });
assert.deepEqual(await api('/settings'), { registration_open: false });
const pictures = Array.from({ length: 49 }, (_, index) => ({ ...publicPicture, id: String(index) }));
const batches: string[][] = [];
globalThis.fetch = async (url, init) => {
  if (init?.signal?.aborted) throw init.signal.reason;
  const ids = new URL(String(url), 'https://piccove.test').searchParams.get('ids')!.split(',');
  batches.push(ids);
  return new Response(JSON.stringify({ items: ids.filter((id) => id !== '48').reverse().map((id) => ({ ...publicPicture, id, moderation_status: 'passed' })), has_more: false }), { headers: { 'Content-Type': 'application/json' } });
};
const refreshed = await latestPictures(pictures);
assert.deepEqual(batches.map((batch) => batch.length), [48, 1]);
assert.deepEqual(refreshed.map((item) => item.id), pictures.map((item) => item.id));
assert(refreshed[48].deleted_at);
await assert.rejects(latestPictures([picture], false, AbortSignal.abort()), /abort/i);
const credentialBytes = new Uint8Array([0, 127, 128, 255]);
assert.deepEqual(decode(encode(credentialBytes.buffer)), credentialBytes);

// OAuth redirect diagnostics & Google client JSON helper tests
assert.deepEqual(
  inspectOAuthRedirectUri(
    'https://img.example.com/api/v1/storage-oauth/callback',
    'https://img.example.com',
  ),
  { kind: 'ok', origin: 'https://img.example.com' },
);
assert.equal(
  inspectOAuthRedirectUri(
    'http://127.0.0.1:3001/api/v1/storage-oauth/callback',
    'https://img.example.com',
  ).kind,
  'remote_loopback',
);
assert.equal(
  inspectOAuthRedirectUri(
    'http://203.0.113.10:18081/api/v1/storage-oauth/callback',
    'http://203.0.113.10:18081',
  ).kind,
  'non_https_public',
);
assert.equal(
  inspectOAuthRedirectUri(
    'https://img.example.com/api/v1/storage-oauth/callback',
    'https://alias.example.com',
  ).kind,
  'origin_mismatch',
);

assert.equal(parseGoogleClientJson('not-json').ok, false);
const desktopErr = parseGoogleClientJson('{"installed":{"client_id":"x"}}');
assert(!desktopErr.ok && desktopErr.error.includes('桌面应用'));
const saErr = parseGoogleClientJson('{"type":"service_account"}');
assert(!saErr.ok && saErr.error.includes('服务账号'));
const noSecretErr = parseGoogleClientJson('{"web":{"client_id":"cid"}}');
assert(!noSecretErr.ok && noSecretErr.error.includes('client_secret'));
const validGoogle = parseGoogleClientJson(
  JSON.stringify({
    web: {
      client_id: 'cid.apps.googleusercontent.com',
      client_secret: 'GOCSPX-secret',
      project_id: 'piccove-proj',
      redirect_uris: ['https://other.example/cb'],
    },
  }),
  'https://img.example.com/api/v1/storage-oauth/callback',
);
assert(
  validGoogle.ok &&
    validGoogle.clientId === 'cid.apps.googleusercontent.com' &&
    validGoogle.clientSecret === 'GOCSPX-secret' &&
    validGoogle.projectId === 'piccove-proj' &&
    Boolean(validGoogle.warning),
);
assert.equal(
  looksLikeUuidSecretId('a1b2c3d4-e5f6-7890-abcd-ef1234567890'),
  true,
);
assert.equal(looksLikeUuidSecretId('8kQ8Q~xYzAbCdEfGhIjKlMnOpQr'), false);
assert.equal(OAUTH_ERROR_DETAILS.drive_api_failed.step, 1);
assert.equal(OAUTH_ERROR_DETAILS.access_denied.step, 2);

console.log('Web helper checks passed: link formats, sharing access matrix, API errors, OAuth helpers and credentials.');
