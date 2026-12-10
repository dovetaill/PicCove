// Run against the same offline production-build fixture as settings-layout.test.mjs.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { pathToFileURL } from 'node:url';

assert.notEqual(process.getuid(), 0);
const dir = process.env.PICCOVE_UI_FIXTURE;
const { chromium } = await import(pathToFileURL(process.env.PICCOVE_PLAYWRIGHT));
const browser = await chromium.launch({ executablePath: `${dir}/browser/chrome-linux64/chrome`, args: ['--no-sandbox', '--disable-dev-shm-usage'] });
try {
  const page = await browser.newPage({ viewport: { width: 1440, height: 960 } });
  page.setDefaultTimeout(6000);
  const errors = [], calls = [], uploads = [], pictures = [], albums = [], tokens = [];
  page.on('pageerror', e => errors.push(e.message));
  const origin = 'https://piccove.test';
  const MiB = 1024 ** 2;
  let settings = { registration_open: false, video_upload_enabled: false, max_image_bytes: 10 * MiB, max_video_bytes: 100 * MiB };
  const common = { enabled: true, default: false, count: 0, used_bytes: 0, available_bytes: null, max_bytes: null, delivery_mode: 'proxy', health_status: 'untested' };
  const locations = [
    { ...common, id: 'disk', kind: 'local', category: 'local', name: '宿主机', path: '/data/uploads', config: {}, provider: 'local_fs', default: true,
      host_path: null, backing_kind: 'docker_volume', available_bytes: 16 * 1024 ** 3 },
    { ...common, id: 'bucket', kind: 's3', category: 'object_storage', name: '原片桶', provider: 'cloudflare_r2', allow_user_select: true,
      config: { bucket: 'originals', endpoint: 'https://store.test:8443', prefix: '/家庭 影像', region: 'auto', path_style: true } },
  ];
  let failProbe = false, denySave = false, movie;
  const thumb = 'data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7';
  await page.route('**/*', async route => {
    const req = route.request(), url = new URL(req.url());
    if (url.origin !== origin) return route.abort();
    const path = url.pathname, method = req.method();
    if (path.startsWith('/api/v1/')) {
      const api = path.slice(7);
      const data = req.headers()['content-type']?.includes('application/json') ? req.postDataJSON() : undefined;
      calls.push({ api, method, data, query: url.searchParams });
      const json = (body, status = 200) => route.fulfill({ json: body, status });
      if (api === '/me') return json({ user: { id: 'u', username: 'admin', is_admin: true, quota_bytes: 2 ** 30 }, used_bytes: 0 });
      if (api === '/admin/overview') return json({ users_total: 1, users_disabled: 0, users_banned: 0, images_total: pictures.length, images_public: pictures.length, used_bytes: 0, registration_open: settings.registration_open, reviews_pending: 0, jobs_active: 0 });
      if (api === '/me/security') return json({ passkeys: [], api_tokens: tokens });
      if (api === '/me/tokens' && method === 'GET') return json(tokens);
      if (api === '/me/tokens' && method === 'POST') {
        const token = { id: 'test-token', name: data.name, token_prefix: 'pcv_12345678', scopes: data.scopes, default_public: data.default_public,
          default_album_id: data.default_album_id, default_scene: data.default_scene, default_storage_id: data.default_storage_id, default_storage_name: '原片桶',
          expires_at: null, rate_limit_per_min: data.rate_limit_per_min, last_used_at: null, created_at: new Date().toISOString() };
        tokens.push(token);
        return json({ ...token, token: 'fixture' }, 201);
      }
      if (api === '/settings') { if (data) settings = { ...settings, ...data }; return json(settings); }
      if (api === '/storage-locations/selectable') return json({ items: locations });
      if (api === '/storage-locations/sftp-host-key') return json({ algorithm: 'ssh-ed25519', fingerprint: 'SHA256:fixture', public_key: 'ssh-ed25519 fixture' });
      if (api === '/storage-locations' && method === 'GET') return json({ items: locations, allowed_roots: ['/data'], oauth_redirect_uri: origin + '/api/v1/storage-oauth/callback' });
      if (api.endsWith('/probe')) return failProbe ? json({ error: '远程配额探测失败' }, 502) : json({ health_status: 'ok' });
      if (api.startsWith('/storage-locations') && data) return denySave ? json({ error: '存储名称已存在' }, 409) : route.fulfill({ status: 204 });
      if (api === '/storage-oauth/start') return json({ authorize_url: origin + '/authorize-fixture' });
      if (api === '/storage-oauth/session/ticket') return json({ kind: 'gdrive', email: 'owner@example.test', account_id: 'owner@example.test', root_folder_id: 'root-id' });
      if (api === '/albums') {
        if (data) { const album = { ...data, id: 'aaaa1111-1111-4111-8111-111111111111' }; albums.push(album); return json(album); }
        return json(albums);
      }
      const album = albums.find(item => api === '/albums/' + item.id);
      if (album && method === 'PATCH') return json(Object.assign(album, data));
      if (api === '/images' && method === 'POST') {
        const form = await new Response(req.postDataBuffer(), { headers: req.headers() }).formData();
        const file = form.get('file'), poster = form.get('poster');
        uploads.push({ file: file.name, poster, storage: url.searchParams.get('storage_id') });
        const result = { id: 'v' + uploads.length, original_name: file.name, user_id: 'u', is_public: true, moderation_status: 'passed', media_kind: 'video',
          duration_ms: 84000, storage_name: '原片桶', storage_kind: 's3', storage_id: 'bucket', width: 160, height: 90,
          size_bytes: file.size, content_type: 'video/webm', url: origin + '/i/' + uploads.length, thumbnail_url: thumb };
        pictures.push(result); return json(result, 201);
      }
      if (api === '/images') return json({ items: pictures, total: pictures.length, has_more: false });
      errors.push('Unexpected API ' + method + ' ' + api);
      return json({ error: 'Unexpected fixture request' }, 400);
    }
    if (path === '/authorize-fixture') return route.fulfill({ contentType: 'text/html', body: '<title>OAuth</title>' });
    if (path.startsWith('/i/')) {
      const range = req.headers().range?.match(/^bytes=(\d+)-(\d*)$/);
      const start = range ? Number(range[1]) : 0, end = range?.[2] ? Number(range[2]) : movie.length - 1;
      return route.fulfill({ contentType: 'video/webm', status: range ? 206 : 200, body: movie.subarray(start, end + 1),
        headers: range ? { 'content-range': `bytes ${start}-${end}/${movie.length}`, 'accept-ranges': 'bytes' } : {} });
    }
    const asset = path.startsWith('/assets/') ? path.slice(1) : 'index.html';
    return route.fulfill({ contentType: asset.endsWith('.js') ? 'text/javascript' : asset.endsWith('.css') ? 'text/css' : 'text/html',
      body: await readFile(`${dir}/admin/dist/${asset}`) });
  });
  const go = path => page.goto(origin + path);
  const dialog = page.getByRole('dialog');
  const click = name => page.getByRole('button', { name, exact: true }).click();
  const choose = async (label, option) => {
    await page.getByRole('combobox', { name: label, exact: true }).click();
    await page.getByRole('option', { name: option, exact: true }).click();
  };
  const last = (api, method) => calls.findLast(c => c.api === api && c.method === method)?.data;
  const noOverflow = async () => assert(await page.evaluate(() =>
    document.documentElement.scrollWidth <= innerWidth &&
    [...document.querySelectorAll('[role="dialog"]')].every(el => el.scrollWidth <= el.clientWidth + 1)));
  const save = async () => { await click('保存存储实例'); await dialog.waitFor({ state: 'hidden' }); };
  const create = async kind => {
    await click('添加远程 / 云端存储'); await dialog.waitFor();
    await choose('存储类型', kind); await page.getByLabel('实例名称').fill(kind + ' 测试');
  };
  await go('/app/admin/settings#settings-registration');
  for (const [name, image, video] of [['轻量图床', 10, 100], ['均衡相册', 25, 500], ['高清原片', 50, 2048], ['影音大盘', 100, 10240]]) {
    await page.getByRole('button', { name: new RegExp(name) }).click();
    assert.equal(await page.getByLabel(/单张图片上限/).inputValue(), String(image));
    assert.equal(await page.getByLabel(/单个视频上限/).inputValue(), String(video));
  }
  await page.getByRole('switch', { name: /允许上传视频/ }).click();
  await click('保存上传限制'); await page.getByText('媒体上传限制已保存', { exact: true }).waitFor();
  assert.deepEqual(last('/settings', 'PATCH'), { video_upload_enabled: true, max_image_bytes: 100 * MiB, max_video_bytes: 10240 * MiB });
  await go('/app/admin/settings#settings-storage');
  await page.getByText('Docker 命名卷 · 容器 /data/uploads', { exact: true }).waitFor();
  const switchCommand = page.getByText('sudo piccovectl config --data-dir /数据盘路径/piccove/storage', { exact: true });
  await switchCommand.waitFor();
  locations[0].available_bytes = 30 * 1024 ** 3;
  await page.reload();
  await page.getByText('Docker 命名卷 · 容器 /data/uploads', { exact: true }).waitFor();
  assert.equal(await switchCommand.count(), 0);
  Object.assign(locations[0], { host_path: '/mnt/photos/piccove/storage/uploads', backing_kind: 'host_bind' });
  await page.reload();
  await page.getByText('宿主机 /mnt/photos/piccove/storage/uploads（容器 /data/uploads）', { exact: true }).waitFor();
  await page.getByRole('heading', { name: '宿主机', exact: true }).waitFor();
  await click('对象存储'); assert.equal(await page.locator('article').count(), 1);
  await page.getByText('originals @ https://store.test:8443').waitFor();
  failProbe = true; await click('测试连接'); await page.getByText('远程配额探测失败', { exact: true }).waitFor();
  await click('编辑'); await save(); assert(!('credentials' in last('/storage-locations/bucket', 'PATCH')));
  await click('编辑'); await page.getByLabel('Secret Access Key').fill('new-secret'); await save();
  assert.deepEqual(last('/storage-locations/bucket', 'PATCH').credentials, { secret_access_key: 'new-secret' });

  await create('远程 SFTP 大盘鸡');
  await page.getByLabel('主机地址').fill('2001:db8::22'); await page.getByLabel('端口').fill('2222');
  await click('一键获取主机指纹'); await page.getByText(/ssh-ed25519 · SHA256:fixture/).waitFor();
  assert.deepEqual(last('/storage-locations/sftp-host-key', 'POST'), { host: '2001:db8::22', port: 2222 });
  await page.getByLabel('用户名').fill('alice'); await page.getByLabel('远程根目录').fill('/家庭/2026 视频');
  await choose('认证方式', 'SSH 私钥'); await page.getByLabel('SSH 私钥', { exact: true }).fill('key-data');
  await page.getByLabel('私钥口令（可选）').fill('passphrase');
  await page.getByLabel('容量软上限（GiB）').fill('1.5');
  await page.getByRole('switch', { name: '用户可选' }).click();
  denySave = true; await click('保存存储实例'); await dialog.getByRole('alert').getByText('存储名称已存在').waitFor();
  denySave = false; await save();
  let payload = last('/storage-locations', 'POST');
  assert.equal(payload.provider, 'sftp'); assert.equal(payload.max_bytes, 1.5 * 1024 * MiB);
  assert(payload.enabled && payload.allow_user_select);
  assert.deepEqual(payload.credentials, { private_key: 'key-data', passphrase: 'passphrase' });
  assert.deepEqual(payload.config, { host: '2001:db8::22', port: 2222, username: 'alice', root_path: '/家庭/2026 视频', host_key: 'ssh-ed25519 fixture' });
  await create('OpenList 聚合网盘');
  await page.getByLabel('服务地址').fill('http://10.0.0.9:5244'); await page.getByLabel('挂载路径').fill('/百度 盘');
  await page.getByLabel('永久令牌', { exact: true }).fill('token'); await save();
  payload = last('/storage-locations', 'POST'); assert.equal(payload.provider, 'openlist'); assert.deepEqual(payload.credentials, { token: 'token' });
  assert.deepEqual(payload.config, { base_url: 'http://10.0.0.9:5244', mount_path: '/百度 盘' });
  await create('远程 WebDAV'); await page.getByLabel('服务地址').fill('https://[::1]:8443/dav');
  await choose('认证方式', '用户名和密码'); await page.getByLabel('用户名').fill('dav'); await page.getByLabel('密码', { exact: true }).fill('pw');
  await page.getByRole('switch', { name: /直接 PUT/ }).click(); await save();
  payload = last('/storage-locations', 'POST'); assert.equal(payload.provider, 'webdav'); assert(payload.config.direct_put); assert.deepEqual(payload.credentials, { password: 'pw' });
  await create('远程 FTP/FTPS');
  for (const [name, port] of [['隐式 FTPS', 990], ['明文 FTP', 21], ['显式 FTPS (推荐)', 21]]) {
    await choose('FTP 协议', name); assert.equal(await page.getByLabel('端口').inputValue(), String(port));
  }
  await page.getByLabel('主机地址').fill('10.0.0.7'); await page.getByLabel('用户名').fill('ftp'); await page.getByLabel('密码', { exact: true }).fill('ftp-pw'); await save();
  assert.equal(last('/storage-locations', 'POST').provider, 'ftps_explicit');
  await create('对象存储（R2/OSS/COS/S3）');
  for (const [name, region, style] of [['阿里云 OSS', 'cn-hangzhou', false], ['腾讯云 COS', 'ap-guangzhou', false], ['AWS S3', 'us-east-1', false], ['通用 S3', 'us-east-1', true], ['Cloudflare R2', 'auto', true]]) {
    await choose('对象存储模板', name); assert.equal(await page.getByLabel('区域 Region').inputValue(), region);
    assert.equal(await page.getByRole('switch', { name: /路径式寻址/ }).isChecked(), style);
  }
  await page.getByLabel('Endpoint').fill('https://example.test'); await page.getByLabel('存储桶 Bucket').fill('backup');
  await page.getByLabel('Access Key ID').fill('id'); await page.getByLabel('Secret Access Key').fill('secret');
  await choose('文件分发方式', '公开 CDN 跳转'); await page.getByLabel('公开访问地址').fill('https://cdn.test/media');
  for (const width of [1440, 390]) { await page.setViewportSize({ width, height: 844 }); await noOverflow(); }
  await save(); payload = last('/storage-locations', 'POST');
  assert.equal(payload.delivery_mode, 'public_cdn_redirect'); assert.equal(payload.public_base_url, 'https://cdn.test/media'); assert.equal(payload.max_bytes, null);
  await create('Microsoft OneDrive');
  assert.equal(await page.getByLabel('导入 Google OAuth 客户端 JSON').count(), 0);
  await click('OneDrive 分步接入教程（4 步）');
  await page.getByText('Microsoft OneDrive 云盘分步接入向导').waitFor();
  await click('下一步'); await page.getByText(/务必复制 Value 列/).waitFor();
  await page.keyboard.press('Escape');
  await page.getByText('Microsoft OneDrive 云盘分步接入向导').waitFor({ state: 'hidden' });
  assert.equal(await page.getByLabel('实例名称').inputValue(), 'Microsoft OneDrive 测试');
  await page.getByRole('switch', { name: /手动粘贴令牌/ }).click();
  await page.getByLabel('Client Secret', { exact: true }).fill('a1b2c3d4-e5f6-7890-abcd-ef1234567890');
  await page.getByText(/格式像 UUID/).waitFor();
  for (const [field, value] of [['Client ID', 'client'], ['Client Secret', 'secret'], ['Refresh Token', 'refresh']]) await page.getByLabel(field, { exact: true }).fill(value);
  await save(); payload = last('/storage-locations', 'POST');
  assert.deepEqual(payload.credentials, { client_id: 'client', client_secret: 'secret', refresh_token: 'refresh' });
  assert.equal(payload.config.root_path, '/PicCove'); assert.equal(payload.config.tenant, 'common');
  await create('Google Drive');
  await dialog.getByText(origin + '/api/v1/storage-oauth/callback').waitFor();
  await click('Google Drive 分步接入教程（4 步）');
  await page.getByText('Google Drive 云盘分步接入向导').waitFor();
  for (const width of [1440, 390]) { await page.setViewportSize({ width, height: 844 }); await noOverflow(); }
  await page.setViewportSize({ width: 1440, height: 960 });
  await click('下一步'); await click('下一步');
  await page.getByText('创建「Web 应用」客户端并导入 JSON（或粘贴密钥）').waitFor();
  await page.getByLabel('导入 Google OAuth 客户端 JSON').setInputFiles({
    name: 'desktop.json',
    mimeType: 'application/json',
    buffer: Buffer.from('{"installed":{"client_id":"bad"}}'),
  });
  await page.getByLabel('Google Drive 云盘分步接入向导').getByText(/桌面应用/).waitFor();
  await page.keyboard.press('Escape');
  await page.getByText('Google Drive 云盘分步接入向导').waitFor({ state: 'hidden' });
  await dialog.getByRole('alert').getByText(/桌面应用/).waitFor();
  await page.getByLabel('导入 Google OAuth 客户端 JSON').setInputFiles({
    name: 'web-client.json',
    mimeType: 'application/json',
    buffer: Buffer.from(JSON.stringify({
      web: {
        client_id: 'oauth-id',
        client_secret: 'oauth-secret',
        project_id: 'demo-proj',
        redirect_uris: [origin + '/api/v1/storage-oauth/callback'],
      },
    })),
  });
  assert.equal(await page.getByLabel('Client ID').inputValue(), 'oauth-id');
  assert.equal(await page.getByLabel('Client Secret').inputValue(), 'oauth-secret');
  await click('跳转浏览器 OAuth 授权'); await page.waitForURL('**/authorize-fixture');
  assert.deepEqual(last('/storage-oauth/start', 'POST'), { kind: 'gdrive', client_id: 'oauth-id', client_secret: 'oauth-secret' });
  await go('/app/admin/settings?oauth_error=access_denied&kind=gdrive#settings-storage');
  await page.getByText('未获得云盘授权（已取消或应用访问被拒）').waitFor();
  assert.equal(new URL(page.url()).search, '');
  await go('/app/admin/settings?tab=all&oauth_ticket=ticket#settings-storage');
  await dialog.waitFor(); assert.equal(new URL(page.url()).search, '?tab=all');
  assert.equal(await page.getByLabel('账号标识').inputValue(), 'owner@example.test'); assert.equal(await page.getByLabel('根文件夹 ID').inputValue(), 'root-id');
  await save(); payload = last('/storage-locations', 'POST'); assert.equal(payload.oauth_ticket, 'ticket'); assert(!('credentials' in payload));
  locations.push({ ...common, id: 'drive', name: '家庭云盘', kind: 'gdrive', category: 'cloud_drive', provider: 'google_drive', health_status: 'auth_expired', config: { account_id: 'owner@example.test' } });
  await go('/app/admin/settings#settings-storage');
  await page.locator('article').filter({ hasText: '家庭云盘' }).getByRole('button', { name: '编辑' }).click();
  await page.getByLabel('Client ID').fill('reconnect'); await page.getByLabel('Client Secret').fill('secret');
  await click('跳转浏览器 OAuth 授权'); await page.waitForURL('**/authorize-fixture');
  assert.deepEqual(last('/storage-oauth/start', 'POST'), { kind: 'gdrive', storage_id: 'drive', client_id: 'reconnect', client_secret: 'secret' });
  console.log('PASS media presets, storage categories, protocol forms, partial secret updates, errors, OAuth ticket and reconnect');

  await go('/app/upload');
  await page.locator('input[accept*="video/quicktime"]').waitFor({ state: 'attached' });
  await choose('存储位置', '原片桶 · 对象存储');
  movie = Buffer.from(await page.evaluate(async () => {
    const canvas = document.createElement('canvas'); canvas.width = 160; canvas.height = 90;
    const ctx = canvas.getContext('2d'), stream = canvas.captureStream(10);
    const recorder = new MediaRecorder(stream, { mimeType: 'video/webm;codecs=vp8' }), parts = [];
    const finished = new Promise(resolve => { recorder.ondataavailable = e => parts.push(e.data); recorder.onstop = resolve; });
    recorder.start(); ctx.fillStyle = '#246'; ctx.fillRect(0, 0, 160, 90);
    await new Promise(resolve => setTimeout(resolve, 200)); ctx.fillStyle = '#482'; ctx.fillRect(0, 0, 160, 90);
    await new Promise(resolve => setTimeout(resolve, 200)); recorder.stop(); await finished;
    stream.getTracks().forEach(t => t.stop());
    return [...new Uint8Array(await new Blob(parts).arrayBuffer())];
  }));
  await page.locator('input[type=file]').first().setInputFiles({ name: 'clip.webm', mimeType: 'video/webm', buffer: movie });
  await page.getByAltText('clip.webm').waitFor();
  await page.reload(); await page.getByRole('button', { name: /开始上传（1/ }).waitFor();
  assert((await page.getByRole('combobox', { name: '存储位置' }).innerText()).includes('原片桶'));
  await page.getByRole('button', { name: /开始上传（1/ }).click(); await page.getByText('媒体上传完成', { exact: true }).waitFor();
  assert.equal(uploads[0].storage, 'bucket'); assert.equal(uploads[0].poster.type, 'image/jpeg'); assert(uploads[0].poster.size > 0);
  await page.locator('input[type=file]').first().setInputFiles({ name: 'undecodable.mov', mimeType: 'video/quicktime', buffer: Buffer.from('unreadable') });
  await Promise.all([
    page.waitForResponse(r => r.url().includes('/images?') && r.request().method() === 'POST'),
    page.getByRole('button', { name: /开始上传（1/ }).click(),
  ]);
  assert.equal(uploads[1].poster, null);

  await click('快速新建相册'); await page.getByLabel('名称', { exact: true }).fill('家庭录像');
  await choose('默认存储位置', '原片桶 · 对象存储'); await click('创建相册'); await dialog.waitFor({ state: 'hidden' });
  assert.equal(last('/albums', 'POST').default_storage_id, 'bucket');
  await go('/app/albums'); await click('相册操作 家庭录像');
  await page.getByRole('menuitem', { name: '编辑相册 家庭录像' }).click();
  await choose('默认存储位置', '跟随系统默认'); await click('保存'); await dialog.waitFor({ state: 'hidden' });
  assert.equal(last('/albums/' + albums[0].id, 'PATCH').default_storage_id, null);
  await go('/app/tokens');
  await click('连接 PicGo / Typora / ShareX');
  await page.getByText('桌面图床工具与笔记软件接入教程').waitFor();
  await page.keyboard.press('Escape');
  await page.getByText('桌面图床工具与笔记软件接入教程').waitFor({ state: 'hidden' });
  await click('生成上传令牌');
  await choose('默认存储位置', '原片桶 · 对象存储'); await page.getByLabel('当前密码', { exact: true }).fill('fixture');
  await page.getByLabel('令牌备注名称').fill('移动上传'); await click('创建令牌');
  await page.getByText('令牌「移动上传」已创建').waitFor();
  await page.getByRole('tab', { name: 'ShareX 截图' }).click();
  await page.getByText('下载 .sxcu 配置文件').waitFor();
  const [download] = await Promise.all([page.waitForEvent('download'), click('下载 .sxcu 配置文件')]);
  const config = JSON.parse(await readFile(await download.path(), 'utf8'));
  assert.equal(config.RequestURL, origin + '/api/v1/images');
  assert.equal(config.Headers.Authorization, 'Bearer fixture');
  assert.equal(config.FileFormName, 'file');
  assert.equal(last('/me/tokens', 'POST').default_storage_id, 'bucket');
  assert.deepEqual(last('/me/tokens', 'POST').scopes, ['images:upload']);
  assert.equal(last('/me/tokens', 'POST').expires_in_days, null);

  await go('/app'); await choose('筛选存储位置', '原片桶');
  await page.waitForFunction(() => location.search.includes('storage_id=bucket'));
  await page.getByText('▶ 01:24', { exact: true }).first().waitFor();
  assert(calls.some(c => c.api === '/images' && c.query.get('storage_id') === 'bucket'));
  const mediaRequests = [];
  page.on('request', r => { if (r.url().includes('/i/')) mediaRequests.push(r.url()); });
  await page.getByAltText('clip.webm', { exact: true }).click();
  const player = dialog.locator('video'); await player.waitFor(); assert(await player.evaluate(v => v.playsInline && v.controls && !!v.poster));
  assert.equal(await dialog.getByRole('button', { name: /旋转|放大|缩小/ }).count(), 0); assert.equal(await dialog.getByRole('link', { name: 'AI 微调' }).count(), 0);
  await player.evaluate(v => v.play()); assert(mediaRequests.length > 0 && mediaRequests.every(url => url.endsWith('/i/1')));
  await click('查看详情'); await dialog.locator('video').waitFor(); await dialog.getByText('所在存储实例').waitFor();
  await dialog.getByText('原片桶', { exact: true }).waitFor(); await dialog.getByText('01:24', { exact: true }).waitFor();
  assert(!calls.some(c => c.api.endsWith('/faces'))); await noOverflow();
  console.log('PASS actual WebM poster, fallback, persisted selection, native playback, storage filter, album and token binding');

  await go('/app/upload'); await page.locator('input[accept*="video/mp4"]').waitFor({ state: 'attached' });
  // A decoder without either loadeddata or error must still release the upload.
  await page.evaluate(() => {
    Object.defineProperty(HTMLVideoElement.prototype, 'src', { configurable: true, set() { window.captureStarted = performance.now(); } });
  });
  await page.locator('input[type=file]').first().setInputFiles({ name: 'stalled.mov', mimeType: 'video/quicktime', buffer: Buffer.from('stalled') });
  await Promise.all([
    page.waitForResponse(r => r.url().includes('/images?') && r.request().method() === 'POST', { timeout: 8000 }),
    page.getByRole('button', { name: /开始上传（1/ }).click(),
  ]);
  assert.equal(uploads[2].poster, null);
  assert(await page.evaluate(() => performance.now() - window.captureStarted >= 3900));
  console.log('PASS silent video decoder releases the upload after the four-second deadline');

  settings = { ...settings, video_upload_enabled: false, max_image_bytes: MiB, max_video_bytes: 10 * MiB };
  await go('/app/upload'); await page.getByText(/单张最大 1 MiB/).waitFor();
  const input = page.locator('input[type=file]').first();
  assert(!(await input.getAttribute('accept')).includes('video/'));
  await input.setInputFiles([
    { name: 'large.png', mimeType: 'image/png', buffer: Buffer.alloc(MiB + 1) },
    { name: 'disabled.webm', mimeType: 'video/webm', buffer: movie },
  ]);
  await page.getByText('单张图片超过 1 MiB 限制', { exact: true }).first().waitFor();
  await page.getByText('站点已关闭视频上传', { exact: true }).first().waitFor();
  settings.video_upload_enabled = true;
  await page.reload(); await page.locator('input[accept*="video/mp4"]').waitFor({ state: 'attached' });
  await input.evaluate((el, length) => {
    const data = new DataTransfer();
    data.items.add(new File([new Uint8Array(length)], 'large.mp4', { type: 'video/mp4' }));
    el.files = data.files; el.dispatchEvent(new Event('change', { bubbles: true }));
  }, settings.max_video_bytes + 1);
  await page.getByText('单个视频超过 10 MiB 限制', { exact: true }).first().waitFor();
  assert.equal(uploads.length, 3);
  assert.deepEqual(errors, []);
  console.log('PASS independent image and video size limits and disabled video uploads');
} finally {
  await browser.close();
}
