// End-to-end Playwright Chromium verification for all 5 UX Evolution modules:
// 1. Settings card top spacing & responsive layout (/app/admin/settings#settings-ai)
// 2. Sidebar collapse -> hover peek over header -> click Pin (`固定展开侧边栏`) real mouse trajectory
// 3. Dedicated Upload Workspace (/app/upload): Staging Area thumbnails, pre-upload drag/button reorder,
//    3-way concurrent out-of-order upload completion -> 100% deterministic #1..#N forum link output,
//    plus post-upload live drag reorder
// 4. Full-mode Private Link Sharing (burn-after-reading + custom TTL/views)
// 5. Gallery Timeline sticky day header + Albums 3-Tab (Custom sub-albums, AI Smart Albums, Virtual Date Archive)
import assert from 'node:assert/strict';
import { deflateSync } from 'node:zlib';
import { readFile } from 'node:fs/promises';
import { pathToFileURL } from 'node:url';

assert.notEqual(process.getuid(), 0);
const dir = process.env.PICCOVE_UI_FIXTURE;
assert(dir?.startsWith('/'), 'PICCOVE_UI_FIXTURE must be an absolute disposable path');
const { chromium } = await import(pathToFileURL(process.env.PICCOVE_PLAYWRIGHT));

function crc32(buf) {
  let c = 0xffffffff;
  for (const byte of buf) {
    c ^= byte;
    for (let k = 0; k < 8; k++) c = (c >>> 1) ^ (0xedb88320 & -(c & 1));
  }
  return (c ^ 0xffffffff) >>> 0;
}

function pngChunk(type, data) {
  const typeBuf = Buffer.from(type, 'ascii');
  const lenBuf = Buffer.alloc(4);
  lenBuf.writeUInt32BE(data.length, 0);
  const crcBuf = Buffer.alloc(4);
  crcBuf.writeUInt32BE(crc32(Buffer.concat([typeBuf, data])), 0);
  return Buffer.concat([lenBuf, typeBuf, data, crcBuf]);
}

function makeValidPngBuffer(r, g, b) {
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(16, 0);
  ihdr.writeUInt32BE(12, 4);
  ihdr[8] = 8;
  ihdr[9] = 2;
  const row = Buffer.alloc(1 + 16 * 3);
  for (let x = 0; x < 16; x++) {
    row[1 + x * 3] = r;
    row[2 + x * 3] = g;
    row[3 + x * 3] = b;
  }
  const raw = Buffer.concat(Array.from({ length: 12 }, () => row));
  return Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
    pngChunk('IHDR', ihdr),
    pngChunk('IDAT', deflateSync(raw)),
    pngChunk('IEND', Buffer.alloc(0)),
  ]);
}

const browser = await chromium.launch({
  executablePath: `${dir}/browser/chrome-linux64/chrome`,
  headless: true,
  args: ['--no-sandbox', '--disable-dev-shm-usage'],
});

try {
  const page = await browser.newPage({ viewport: { width: 1440, height: 960 } });
  page.setDefaultTimeout(7000);
  const errors = [];
  page.on('pageerror', (err) => errors.push(err.message));

  await page.addInitScript(() => {
    Object.defineProperty(navigator, 'clipboard', {
      value: {
        writeText: async (text) => {
          window.copiedText = text;
        },
      },
    });
  });

  const owner = '11111111-1111-4111-8111-111111111111';
  const rootAlbumId = 'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa';
  const childAlbumId = 'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb';

  let aiConfig = {
    generation_mode: 'images',
    generation: { base_url: 'https://provider.test/v1', key: '', model: '' },
    image_model: 'gpt-image-1',
    moderation: { base_url: 'https://provider.test/v1', key: '', model: 'vision-mod' },
    moderation_enabled: true,
    classification_enabled: false,
    classification_use_moderation: true,
    classification: { base_url: '', key: '', model: '' },
    before_publish: false,
    daily_limit: 20,
    concurrent_limit: 1,
    ban_threshold: 5,
    generation_key_set: true,
    moderation_key_set: true,
    classification_key_set: false,
  };

  const albums = [
    { id: rootAlbumId, name: '旅行摄影', description: '年度旅行总集', image_count: 1, cover_id: 'img-priv' },
    { id: childAlbumId, name: '上海外滩', description: '子相册目录', parent_id: rootAlbumId, image_count: 1, cover_id: 'img-pub' },
  ];

  const galleryImages = [
    {
      id: 'img-pub',
      user_id: owner,
      album_id: childAlbumId,
      original_name: 'bund-sunset.png',
      size_bytes: 2048,
      width: 1600,
      height: 1200,
      created_at: '2026-05-20T08:00:00Z',
      taken_at: '2026-05-20T05:14:00Z',
      location_name: '上海',
      ai_category: 'scenery',
      ai_status: 'completed',
      ai_tags: ['外滩', '日落'],
      deleted_at: null,
      is_public: true,
      moderation_status: 'passed',
      moderation_hold: false,
      url: 'http://piccove.test/i/2026/05/20/img-pub.png',
      thumbnail_url: 'http://piccove.test/api/v1/images/img-pub/thumbnail',
    },
    {
      id: 'img-priv',
      user_id: owner,
      album_id: rootAlbumId,
      original_name: 'secret-draft.png',
      size_bytes: 4096,
      width: 1200,
      height: 900,
      created_at: '2026-05-19T10:00:00Z',
      taken_at: null,
      location_name: null,
      ai_category: null,
      ai_status: null,
      ai_tags: [],
      deleted_at: null,
      is_public: false,
      moderation_status: 'passed',
      moderation_hold: false,
      url: 'http://piccove.test/i/2026/05/19/img-priv.png',
      thumbnail_url: 'http://piccove.test/api/v1/images/img-priv/thumbnail',
    },
  ];

  const shares = [];
  const sharePayloads = [];
  const heldUploads = new Map(); // filename -> { query, resolve }
  const uploadCalls = [];
  let failDetailOnce = true;

  await page.route('**/*', async (route) => {
    const u = new URL(route.request().url());
    if (u.hostname !== 'piccove.test') return route.abort();
    const path = u.pathname;
    const method = route.request().method();
    const json = (body, status = 200) =>
      route.fulfill({ status, contentType: 'application/json', body: JSON.stringify(body) });

    if (path.endsWith('/thumbnail') || path.startsWith('/i/')) {
      return route.fulfill({
        contentType: 'image/svg+xml',
        body: '<svg xmlns="http://www.w3.org/2000/svg" width="320" height="240"><rect width="320" height="240" fill="#60a5fa"/></svg>',
      });
    }

    if (path.startsWith('/api/v1/')) {
      const api = path.slice(7);
      if (api === '/me') {
        return json({
          user: { id: owner, username: 'admin', is_admin: true, quota_bytes: 1073741824 },
          used_bytes: 6144,
        });
      }
      if (api === '/admin/overview') {
        return json({
          users_total: 2,
          users_disabled: 0,
          users_banned: 0,
          images_total: galleryImages.length,
          images_public: 1,
          used_bytes: 6144,
          registration_open: false,
          reviews_pending: 0,
          jobs_active: 0,
        });
      }
      if (api === '/settings') return json({ registration_open: false });
      if (api === '/admin/ai') {
        if (method === 'PATCH') {
          aiConfig = { ...aiConfig, ...route.request().postDataJSON() };
          return route.fulfill({ status: 204 });
        }
        return json(aiConfig);
      }
      if (api === '/albums') {
        if (method === 'POST') {
          const created = {
            id: 'cccccccc-cccc-4ccc-8ccc-cccccccccccc',
            ...route.request().postDataJSON(),
          };
          albums.push(created);
          return json(created, 201);
        }
        return json(albums);
      }
      if (api === '/albums/smart') {
        return json({
          ai_enabled: true,
          pending_count: 0,
          unclassified_count: 1,
          categories: [{ category: 'scenery', count: 1, cover_id: 'img-pub' }],
          locations: [{ location: '上海', count: 1, cover_id: 'img-pub' }],
          people_summary: { enabled: false, models_ready: false, ready_count: 0, singleton_count: 0, pending_count: 0 },
          places_summary: { cities: [], geocoder_enabled: false, pending_count: 0 },
        });
      }
      if (api === '/images/img-priv/faces' && method === 'GET') return json([]);
      if (api === '/images/timeline-buckets') {
        return json({
          days: [
            { date: '2026-05-20', count: 1, cover_id: 'img-pub' },
            { date: '2026-05-19', count: 1, cover_id: 'img-priv' },
          ],
        });
      }
      if (api === '/images' && method === 'GET') {
        if (u.searchParams.has('content_hash')) return json({ items: [], has_more: false, total: 0 });
        let found = [...galleryImages];
        if (u.searchParams.has('ids')) {
          const ids = u.searchParams.get('ids').split(',');
          found = found.filter((i) => ids.includes(i.id));
        }
        if (u.searchParams.has('album_id')) {
          found = found.filter((i) => i.album_id === u.searchParams.get('album_id'));
        }
        if (u.searchParams.has('ai_category')) {
          found = found.filter((i) => i.ai_category === u.searchParams.get('ai_category'));
        }
        return json({ items: found, has_more: false, total: found.length });
      }
      if (api === '/images' && method === 'POST') {
        const rawBody = route.request().postDataBuffer().toString('latin1');
        const filename = rawBody.match(/filename="([^"]+)"/)[1];
        uploadCalls.push({
          filename,
          album_id: u.searchParams.get('album_id'),
          strip_metadata: u.searchParams.get('strip_metadata'),
          private: u.searchParams.get('private'),
        });
        heldUploads.set(filename, {
          fulfillSuccess: async () => {
            const slug = filename.replace(/\.png$/, '');
            const created = {
              id: `id-${slug}`,
              user_id: owner,
              album_id: u.searchParams.get('album_id'),
              original_name: filename,
              size_bytes: 512,
              width: 16,
              height: 12,
              created_at: '2026-05-20T12:00:00Z',
              deleted_at: null,
              is_public: u.searchParams.get('private') !== 'true',
              moderation_status: 'passed',
              moderation_hold: false,
              url: `http://piccove.test/i/2026/05/20/${slug}.png`,
              thumbnail_url: `http://piccove.test/api/v1/images/id-${slug}/thumbnail`,
            };
            galleryImages.unshift(created);
            heldUploads.delete(filename);
            await json(created, 201);
          },
          fulfillError: async (status = 500, message = '模拟网络抖动失败') => {
            heldUploads.delete(filename);
            await json({ error: message }, status);
          },
        });
        return;
      }
      if (api === '/images/img-priv/shares') {
        if (method === 'POST') {
          const payload = route.request().postDataJSON();
          sharePayloads.push(payload);
          const created = {
            id: `share-${shares.length + 1}`,
            expires_at: payload.forever ? null : '2026-05-20T13:00:00Z',
            created_at: '2026-05-20T12:00:00Z',
            max_views: payload.max_views ?? null,
            view_count: 0,
            read_mode: payload.read_mode || 'direct',
            url: `http://piccove.test/s/${String(shares.length + 1).padStart(32, 'a')}`,
          };
          shares.unshift(created);
          return json(created, 201);
        }
        return json(shares);
      }
      if (api.endsWith('/classification') && method === 'PATCH') {
        return route.fulfill({ status: 204 });
      }
      throw new Error(`Unexpected API request: ${method} ${api}`);
    }

    const file = path.startsWith('/assets/') ? path.slice(1) : 'index.html';
    return route.fulfill({
      contentType: file.endsWith('.js')
        ? 'text/javascript'
        : file.endsWith('.css')
          ? 'text/css'
          : 'text/html',
      body: await readFile(`${dir}/admin/dist/${file}`),
    });
  });

  const noOverflow = async () =>
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth));

  // ===========================================================================
  // 1. /app/admin/settings#settings-ai Card Spacing & Responsive Check
  // ===========================================================================
  await page.goto('http://piccove.test/app/admin/settings#settings-ai');
  await page.getByText('AI 图片生成接口', { exact: true }).waitFor();

  const cardMetrics = await page.evaluate(() => {
    const title = Array.from(document.querySelectorAll('[data-slot="card-title"]')).find(
      (el) => el.textContent?.trim() === 'AI 图片生成接口',
    );
    const header = title.closest('[data-slot="card-header"]');
    const desc = header.querySelector('[data-slot="card-description"]');
    const headerRect = header.getBoundingClientRect();
    const titleRect = title.getBoundingClientRect();
    const descRect = desc.getBoundingClientRect();
    const cs = getComputedStyle(header);
    return {
      paddingTop: parseFloat(cs.paddingTop),
      paddingBottom: parseFloat(cs.paddingBottom),
      topGap: titleRect.top - headerRect.top,
      titleDescGap: descRect.top - titleRect.bottom,
    };
  });
  assert(
    cardMetrics.paddingTop >= 16 && cardMetrics.paddingBottom >= 16,
    `CardHeader vertical padding must be >= 16px, got ${JSON.stringify(cardMetrics)}`,
  );
  assert(
    cardMetrics.topGap >= 15,
    `Title top distance from card border must be >= 15px, got ${cardMetrics.topGap}`,
  );
  assert(
    cardMetrics.titleDescGap >= 4,
    `CardTitle and CardDescription must have clean breathing room, got ${cardMetrics.titleDescGap}`,
  );

  // Enable AI Smart Classification card & save
  await page.getByRole('switch', { name: '开启 AI 智能相册分类' }).click();
  await page.getByRole('button', { name: '保存 AI 设置' }).click();
  await page.getByText('AI 设置已保存', { exact: true }).waitFor();
  assert.equal(aiConfig.classification_enabled, true);

  for (const width of [1440, 1024, 390]) {
    await page.setViewportSize({ width, height: 960 });
    await noOverflow();
  }
  await page.setViewportSize({ width: 1440, height: 960 });
  console.log('PASS 1/5: Settings card header spacing (>=16px), AI classification config & responsive widths');

  // ===========================================================================
  // 2. Sidebar Collapse -> Hover Auto-Expand Over Header -> Click Pin Trajectory
  // ===========================================================================
  await page.getByRole('button', { name: '收起导航' }).click();
  // Immediately collapses to 76px even before pointer moves away (suppressPeek!)
  await page.waitForFunction(
    () => Math.round(document.querySelector('.sidebar').getBoundingClientRect().width) === 76,
  );
  await page.mouse.move(900, 300);
  await page.waitForFunction(
    () => !document.querySelector('.sidebar').hasAttribute('data-suppress-peek'),
  );

  // Move pointer to top-left header zone (x=32, y=32) where <header> previously intercepted hover!
  await page.mouse.move(32, 32);
  await page.waitForFunction(
    () => Math.round(document.querySelector('.sidebar').getBoundingClientRect().width) === 268,
  );

  // Move horizontally across x > 76px inside sidebar-header to click the Pin button (`固定展开侧边栏`)
  const pinBtn = page.getByRole('button', { name: '固定展开侧边栏' });
  await pinBtn.waitFor({ state: 'visible' });
  const pinBox = await pinBtn.boundingBox();
  assert(pinBox.x > 180 && pinBox.y < 64, `Pin button should sit in expanded sidebar header, got ${JSON.stringify(pinBox)}`);
  await page.mouse.move(pinBox.x + pinBox.width / 2, pinBox.y + pinBox.height / 2, { steps: 6 });
  await page.mouse.click(pinBox.x + pinBox.width / 2, pinBox.y + pinBox.height / 2);

  // Move mouse completely away from sidebar -> MUST remain permanently pinned at 268px!
  await page.mouse.move(900, 300);
  await page.waitForTimeout(320);
  const pinnedWidth = await page.evaluate(() =>
    Math.round(document.querySelector('.sidebar').getBoundingClientRect().width),
  );
  assert.equal(pinnedWidth, 268, 'Sidebar must stay fixed at 268px after clicking Pin and moving mouse away');
  console.log('PASS 2/5: Sidebar collapse suppressPeek + hover over header + click Pin permanently fixes width at 268px');

  // ===========================================================================
  // 3. Dedicated Upload Workspace (/app/upload): Staging, Reorder & Order Guarantee
  // ===========================================================================
  await page.getByRole('link', { name: '上传图片', exact: true }).click();
  await page.getByRole('heading', { name: '上传图片', exact: true }).waitFor();

  const pngA = { name: '01-cover.png', mimeType: 'image/png', buffer: makeValidPngBuffer(220, 60, 60) };
  const pngB = { name: '02-detail.png', mimeType: 'image/png', buffer: makeValidPngBuffer(60, 180, 90) };
  const pngC = { name: '03-summary.png', mimeType: 'image/png', buffer: makeValidPngBuffer(60, 110, 230) };

  await page.locator('input[type=file]').first().setInputFiles([pngA, pngB, pngC]);
  await page.getByRole('button', { name: /开始上传（3 张/ }).waitFor();

  // Verify ZERO network uploads fired while in Staging Area, and thumbnails decoded!
  assert.equal(uploadCalls.length, 0, 'Staged files must NOT upload before clicking Start Upload');
  await page.waitForFunction(() => {
    const imgs = Array.from(document.querySelectorAll('img[alt$=".png"]'));
    return imgs.length === 3 && imgs.every((img) => img.complete && img.naturalWidth > 0);
  });

  // Pre-upload reorder: move #2 (02-detail.png) forward to #1!
  // Resulting desired order: #1: 02-detail.png, #2: 01-cover.png, #3: 03-summary.png
  await page.getByRole('button', { name: '前移 02-detail.png' }).click();

  // Select target sub-album & enable EXIF strip before committing
  await page.getByRole('combobox', { name: '上传到相册' }).click();
  await page.getByRole('option', { name: /上海外滩/ }).click();
  await page.getByRole('button', { name: '去隐私信息' }).click();

  // Click Start Upload -> all 3 concurrent workers fire in parallel!
  await page.getByRole('button', { name: /开始上传（3 张/ }).click();
  for (let i = 0; heldUploads.size < 3 && i < 300; i++) {
    await new Promise((r) => setTimeout(r, 10));
  }
  assert.equal(heldUploads.size, 3, 'All 3 staged images must enter 3-way concurrent upload');
  assert(
    uploadCalls.every(
      (c) => c.album_id === childAlbumId && c.strip_metadata === 'true',
    ),
  );

  // Fulfill COMPLETELY OUT OF ORDER:
  // 1st finished: #3 (`03-summary.png`)
  // 2nd finished: #2 (`01-cover.png`)
  // 3rd (`#1 02-detail.png`) fails first with 500, then succeeds on retry LAST!
  await heldUploads.get('03-summary.png').fulfillSuccess();
  await heldUploads.get('01-cover.png').fulfillSuccess();
  if (failDetailOnce) {
    failDetailOnce = false;
    await heldUploads.get('02-detail.png').fulfillError(500);
  }
  await page.getByRole('button', { name: '重试未完成（1）' }).waitFor();
  await page.getByRole('button', { name: '重试未完成（1）' }).click();
  for (let i = 0; !heldUploads.has('02-detail.png') && i < 200; i++) {
    await new Promise((r) => setTimeout(r, 10));
  }
  await heldUploads.get('02-detail.png').fulfillSuccess();
  await page.getByText('图片上传完成', { exact: true }).waitFor();

  // Verify output links strictly match slot order (#1 02-detail -> #2 01-cover -> #3 03-summary), NEVER completion order!
  const codeBox = page.getByRole('textbox', { name: '批量图片链接' });
  await codeBox.waitFor();
  assert.equal(
    await codeBox.inputValue(),
    [
      'http://piccove.test/i/2026/05/20/02-detail.png',
      'http://piccove.test/i/2026/05/20/01-cover.png',
      'http://piccove.test/i/2026/05/20/03-summary.png',
    ].join('\n'),
  );

  // Verify visual per-line thumbnail verification list shows #1, #2, #3 thumbnails & allows instant row swap + zoom preview without affecting batch copy!
  const previewRows = page.locator('[data-slot="batch-links-preview-list"] > div');
  assert.equal(await previewRows.count(), 3);
  assert((await previewRows.nth(0).textContent()).includes('#1'));
  assert((await previewRows.nth(0).textContent()).includes('02-detail.png'));
  assert((await previewRows.nth(1).textContent()).includes('#2'));
  assert((await previewRows.nth(1).textContent()).includes('01-cover.png'));

  // Click thumbnail on #1 in BatchLinksPanel -> opens Lightbox preview directly!
  await page.getByRole('button', { name: '预览第 1 张 02-detail.png' }).click();
  await page.getByRole('button', { name: '关闭预览' }).waitFor();
  await page.getByRole('button', { name: '关闭预览' }).click();

  // Test up/down quick order adjustment right inside BatchLinksPanel (swap #2 up to #1 and back!)
  await page.getByRole('button', { name: '上移第 2 条' }).click();
  await page.waitForFunction(
    () =>
      document.querySelector('textarea[aria-label="批量图片链接"]')?.value.startsWith(
        'http://piccove.test/i/2026/05/20/01-cover.png\n',
      ),
  );
  await page.getByRole('button', { name: '下移第 1 条' }).click();
  await page.waitForFunction(
    () =>
      document.querySelector('textarea[aria-label="批量图片链接"]')?.value.startsWith(
        'http://piccove.test/i/2026/05/20/02-detail.png\n',
      ),
  );

  // Verify BBCode & BBCode Thumbnail forum formats + one-click copy
  await page.getByRole('tab', { name: 'BBCode 论坛' }).click();
  assert.equal(
    await codeBox.inputValue(),
    [
      '[img]http://piccove.test/i/2026/05/20/02-detail.png[/img]',
      '[img]http://piccove.test/i/2026/05/20/01-cover.png[/img]',
      '[img]http://piccove.test/i/2026/05/20/03-summary.png[/img]',
    ].join('\n'),
  );
  await page.getByRole('tab', { name: 'BBCode 缩略图跳转' }).click();
  assert.equal(
    await codeBox.inputValue(),
    [
      '[url=http://piccove.test/i/2026/05/20/02-detail.png][img]http://piccove.test/api/v1/images/id-02-detail/thumbnail[/img][/url]',
      '[url=http://piccove.test/i/2026/05/20/01-cover.png][img]http://piccove.test/api/v1/images/id-01-cover/thumbnail[/img][/url]',
      '[url=http://piccove.test/i/2026/05/20/03-summary.png][img]http://piccove.test/api/v1/images/id-03-summary/thumbnail[/img][/url]',
    ].join('\n'),
  );
  await page.getByRole('button', { name: '复制全部链接' }).click();
  assert.equal(await page.evaluate(() => window.copiedText), await codeBox.inputValue());

  // Uncheck middle card (#2 `01-cover.png`) -> selective copy outputs only #1 and #3
  await page.getByRole('checkbox', { name: '勾选输出 01-cover.png' }).click();
  await page.getByRole('tab', { name: 'URL 直链' }).click();
  assert.equal(
    await codeBox.inputValue(),
    [
      'http://piccove.test/i/2026/05/20/02-detail.png',
      'http://piccove.test/i/2026/05/20/03-summary.png',
    ].join('\n'),
  );
  await page.getByRole('checkbox', { name: '勾选输出 01-cover.png' }).click();

  // Post-upload HTML5 drag-and-drop: drag #3 (`03-summary.png`) onto #1 (`02-detail.png`) -> live reorders links with 0 re-uploads!
  const uploadsBeforePostReorder = uploadCalls.length;
  await page.evaluate(() => {
    const cards = Array.from(document.querySelectorAll('[draggable="true"]'));
    const dt = new DataTransfer();
    cards[2].dispatchEvent(new DragEvent('dragstart', { bubbles: true, cancelable: true, dataTransfer: dt }));
    cards[0].dispatchEvent(new DragEvent('dragover', { bubbles: true, cancelable: true, dataTransfer: dt }));
    cards[0].dispatchEvent(new DragEvent('drop', { bubbles: true, cancelable: true, dataTransfer: dt }));
    cards[2].dispatchEvent(new DragEvent('dragend', { bubbles: true, cancelable: true, dataTransfer: dt }));
  });
  assert.equal(uploadCalls.length, uploadsBeforePostReorder);
  await page.waitForFunction(
    () =>
      document.querySelector('textarea[aria-label="批量图片链接"]')?.value ===
      [
        'http://piccove.test/i/2026/05/20/03-summary.png',
        'http://piccove.test/i/2026/05/20/02-detail.png',
        'http://piccove.test/i/2026/05/20/01-cover.png',
      ].join('\n'),
  );
  // Regression guard: BB quick-copy pills inside BatchSlotCard must NEVER be clipped by card edges across laptop/mobile widths
  for (const width of [1440, 1280, 375]) {
    await page.setViewportSize({ width, height: 960 });
    const bbContained = await page.evaluate(() =>
      Array.from(document.querySelectorAll('[draggable="true"]')).every((card) => {
        const cardRect = card.getBoundingClientRect();
        const bb = Array.from(card.querySelectorAll('button')).find((b) => b.textContent?.trim() === 'BB');
        if (!bb) return false;
        const bbRect = bb.getBoundingClientRect();
        return bbRect.width >= 20 && bbRect.left >= cardRect.left && bbRect.right <= cardRect.right + 0.5;
      }),
    );
    assert(bbContained, `BatchSlotCard BB pill clipped at viewport width ${width}px`);
  }
  await page.setViewportSize({ width: 1440, height: 960 });
  console.log('PASS 3/5: /app/upload Staging Area thumbnails, pre/post drag reorder & out-of-order 3-way upload link order guarantee');

  // ===========================================================================
  // 4. Full-Mode Private Link Sharing & Gallery Timeline View
  // ===========================================================================
  await page.getByRole('link', { name: '图片库', exact: true }).click();
  await page.getByRole('heading', { name: '我的图片库' }).waitFor();

  // Timeline sticky header & copy day links
  await page.getByRole('button', { name: '复制当日外链' }).first().waitFor();

  // Inspect `secret-draft.png` -> create Burn-after-Reading link & verify no right-edge clipping inside ScrollArea Sheet
  await page.getByText('secret-draft.png', { exact: true }).click();
  const detailSheet = page.getByRole('dialog');
  await detailSheet.getByText('受控私密分享（阅后即焚 / 限时限次）').waitFor();
  await detailSheet.getByRole('button', { name: '自定义…' }).click();
  const customContained = await detailSheet.evaluate((sheet) => {
    const sheetRect = sheet.getBoundingClientRect();
    const tenBtn = Array.from(sheet.querySelectorAll('button')).find((b) => b.textContent?.trim() === '10次');
    const r = tenBtn?.getBoundingClientRect();
    return !!r && r.width > 20 && r.right <= sheetRect.right;
  });
  assert(customContained, 'Custom share preset controls must stay within ImageDetailSheet bounds');
  await detailSheet.getByRole('button', { name: '阅后即焚' }).click();
  await detailSheet.getByRole('button', { name: '生成并复制阅后即焚链接' }).click();
  await detailSheet.getByText('确认页防误烧').waitFor();
  const shareActionsContained = await detailSheet.evaluate((sheet) => {
    const sheetRect = sheet.getBoundingClientRect();
    const revokeBtn = Array.from(sheet.querySelectorAll('button')).find((b) => b.textContent?.trim() === '撤销');
    const copyBtn = Array.from(sheet.querySelectorAll('button')).find((b) => b.textContent?.trim() === '复制');
    if (!revokeBtn || !copyBtn) return false;
    const revRect = revokeBtn.getBoundingClientRect();
    const copyRect = copyBtn.getBoundingClientRect();
    return (
      copyRect.width >= 32 &&
      revRect.width >= 36 &&
      copyRect.right <= sheetRect.right &&
      revRect.right <= sheetRect.right
    );
  });
  assert(shareActionsContained, 'Private share Copy/Revoke buttons must never overflow ImageDetailSheet right edge');
  assert.deepEqual(sharePayloads[0], {
    ttl_seconds: 604800,
    max_views: 1,
    read_mode: 'confirm',
  });
  assert.match(await page.evaluate(() => window.copiedText), /\/s\/a*1$/);
  await page.keyboard.press('Escape');
  await detailSheet.waitFor({ state: 'hidden' });
  console.log('PASS 4/5: Gallery Timeline view & Burn-after-Reading private share popover');

  // ===========================================================================
  // 5. Albums 3-Tab Separation (Custom Sub-Albums, AI Smart Albums, Virtual Date Archive)
  // ===========================================================================
  await page.getByRole('link', { name: '相册', exact: true }).click();
  await page.getByRole('heading', { name: '我的相册' }).waitFor();

  // Tab 1: Custom Hierarchical Sub-Albums (root shows `旅行摄影` with `1 子相册`, drill down shows `上海外滩`)
  await page.getByText('1 子相册', { exact: true }).waitFor();
  await page.getByRole('button', { name: '展开 1 个子相册' }).click();
  await page.getByRole('link', { name: '打开相册 上海外滩' }).waitFor();

  // Tab 2: AI Smart Classification
  await page.getByRole('tab', { name: 'AI 智能分类' }).click();
  await page.getByRole('link', { name: '自然景色', exact: true }).waitFor();
  await page.getByRole('link', { name: '上海', exact: true }).waitFor();

  // Tab 3: Virtual Date Archive (Year -> Month -> Day)
  await page.getByRole('tab', { name: '日期归档（年/月/日）' }).click();
  await page.getByText('2026 年', { exact: true }).click();
  await page.getByText('2026 年 5 月', { exact: true }).click();
  await page.getByRole('link', { name: '2026-05-20', exact: true }).waitFor();

  assert.deepEqual(errors, []);
  console.log('PASS 5/5: Albums 3-Tab separation (sub-album hierarchy, AI smart albums & Year/Month/Day virtual archive)');
} finally {
  await browser.close();
}
