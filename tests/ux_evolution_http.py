"""End-to-end HTTP + PostgreSQL + Mock Vision verification for UX Evolution (5 modules).

Runs ONLY against an explicit disposable loopback instance and database (`piccove_ux_*`)
as a non-root user. No external services or production paths are touched.
"""
import concurrent.futures
import hashlib
import http.cookiejar
import http.server
import json
import os
import socket
import struct
import subprocess
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid
import zlib

assert os.geteuid() != 0, 'Run ux_evolution_http.py as non-root'
base = os.environ['PICCOVE_TEST_URL']
db = urllib.parse.urlsplit(os.environ['PICCOVE_TEST_DATABASE_URL'])
assert base.startswith('http://127.0.0.1:')
assert db.hostname == '127.0.0.1' and db.path.startswith('/piccove_ux_')
password = os.environ['PICCOVE_TEST_ADMIN_PASSWORD']
checks = 0
lock = threading.Lock()


def client():
    return urllib.request.build_opener(
        urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar())
    )


def request(
    who,
    path,
    method='GET',
    body=None,
    expected=200,
    raw=False,
    extra_headers=None,
    include_origin=True,
    api_prefix=True,
):
    global checks
    headers = {}
    if include_origin:
        headers['Origin'] = base
    if extra_headers:
        headers.update(extra_headers)
    if isinstance(body, dict):
        body = json.dumps(body).encode()
        headers['Content-Type'] = 'application/json'
    elif isinstance(body, bytes):
        headers.setdefault(
            'Content-Type', 'multipart/form-data; boundary=ux-evo-boundary'
        )
    full_url = base + ('/api/v1' + path if api_prefix else path)
    req = urllib.request.Request(full_url, data=body, headers=headers, method=method)
    try:
        response = who.open(req, timeout=15)
    except urllib.error.HTTPError as err:
        response = err
    data = response.read()
    if expected is not None:
        assert response.status == expected, (
            method,
            path,
            response.status,
            expected,
            data[:400],
        )
    with lock:
        checks += 1
    if expected is None:
        return response.status, data, response.headers
    if raw:
        return data, response.headers
    return (json.loads(data) if data else None), response.headers


def sql(command):
    env = {
        **os.environ,
        'PGHOST': db.hostname,
        'PGPORT': str(db.port),
        'PGUSER': db.username,
        'PGPASSWORD': db.password,
        'PGDATABASE': db.path[1:],
        'PSQL_HISTORY': '/dev/null',
    }
    return subprocess.check_output(
        ['psql', '-X', '-qAt', '-v', 'ON_ERROR_STOP=1', '-c', command],
        env=env,
        text=True,
    )


def png_chunk(kind, payload):
    return (
        struct.pack('!I', len(payload))
        + kind
        + payload
        + struct.pack('!I', zlib.crc32(kind + payload))
    )


def make_png(seed=None, extra_chunks=()):
    ihdr = png_chunk(b'IHDR', struct.pack('!IIBBBBB', 6, 6, 8, 2, 0, 0, 0))
    row_bytes = (
        bytes(((seed + i * 31) % 256 for i in range(18)))
        if seed is not None
        else os.urandom(18)
    )
    idat = png_chunk(b'IDAT', zlib.compress(b''.join(b'\0' + row_bytes for _ in range(6))))
    iend = png_chunk(b'IEND', b'')
    return b'\x89PNG\r\n\x1a\n' + ihdr + b''.join(extra_chunks) + idat + iend


def build_shanghai_exif(latitude_seconds=48):
    """Build a minimal big-endian TIFF payload with DateTimeOriginal +08:00 & Shanghai GPS."""
    # Shanghai: 31 deg 13 min 48 sec N, 121 deg 28 min 26 sec E
    # DateTimeOriginal: "2024:05:20 13:14:00" + OffsetTimeOriginal: "+08:00" -> 2024-05-20T05:14:00Z
    dt_bytes = b'2024:05:20 13:14:00\x00'  # 20 bytes
    tz_bytes = b'+08:00\x00'  # 7 bytes

    def rational(n, d):
        return struct.pack('>II', n, d)

    lat_rationals = rational(31, 1) + rational(13, 1) + rational(latitude_seconds, 1)
    lon_rationals = rational(121, 1) + rational(28, 1) + rational(26, 1)  # 24 bytes

    # Layout offsets from start of TIFF header (0):
    # 0..8: "MM\x00*\x00\x00\x00\x08"
    # 8..38: Root IFD (2 entries: ExifIFD 0x8769, GPSIFD 0x8825): 2 + 2*12 + 4 = 30 bytes (ends at 38)
    # 38..68: Exif IFD (2 entries: 0x9003 DateTimeOriginal, 0x9011 OffsetTimeOriginal): 30 bytes (ends at 68)
    # 68..122: GPS IFD (4 entries: 1='N', 2=lat, 3='E', 4=lon): 2 + 4*12 + 4 = 54 bytes (ends at 122)
    # 122..142: dt_bytes (20)
    # 142..149: tz_bytes (7) + 1 pad = 150
    # 150..174: lat_rationals (24)
    # 174..198: lon_rationals (24)
    header = b'MM\x00*\x00\x00\x00\x08'
    root_ifd = (
        struct.pack('>H', 2)
        + struct.pack('>HHII', 0x8769, 4, 1, 38)
        + struct.pack('>HHII', 0x8825, 4, 1, 68)
        + struct.pack('>I', 0)
    )
    exif_ifd = (
        struct.pack('>H', 2)
        + struct.pack('>HHII', 0x9003, 2, len(dt_bytes), 122)
        + struct.pack('>HHII', 0x9011, 2, len(tz_bytes), 142)
        + struct.pack('>I', 0)
    )
    gps_ifd = (
        struct.pack('>H', 4)
        + struct.pack('>HHI4s', 1, 2, 2, b'N\x00\x00\x00')
        + struct.pack('>HHII', 2, 5, 3, 150)
        + struct.pack('>HHI4s', 3, 2, 2, b'E\x00\x00\x00')
        + struct.pack('>HHII', 4, 5, 3, 174)
        + struct.pack('>I', 0)
    )
    payload = (
        header
        + root_ifd
        + exif_ifd
        + gps_ifd
        + dt_bytes
        + tz_bytes
        + b'\x00'
        + lat_rationals
        + lon_rationals
    )
    assert len(payload) == 198
    return payload


def multipart_file(data, filename='sample.png'):
    return (
        f'--ux-evo-boundary\r\nContent-Disposition: form-data; name="file"; filename="{filename}"\r\nContent-Type: image/png\r\n\r\n'.encode()
        + data
        + b'\r\n--ux-evo-boundary--\r\n'
    )


ai_calls = {'moderation': 0, 'classification': 0}
geocoder_calls = []
nominatim_calls = []


class VisionMockHandler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        url = urllib.parse.urlsplit(self.path)
        query = urllib.parse.parse_qs(url.query)
        if url.path == '/reverse':
            assert self.headers['User-Agent'] == 'PicCove/0.5' and 'key' not in query
            with lock:
                nominatim_calls.append((time.monotonic(), float(query['lat'][0]), float(query['lon'][0])))
            body = json.dumps({'address': {'city': '上海市', 'city_district': '黄浦区第二',
                                           'road': '外滩街道'}}).encode()
        else:
            assert url.path.endswith('/v3/geocode/regeo') and query['key'] == ['ux-geo-secret']
            with lock:
                geocoder_calls.append((url.path, query['location'][0]))
            if url.path.startswith('/denied/'):
                self.send_error(403)
                return
            body = json.dumps({'status': '1', 'regeocode': {'addressComponent': {
                'country': '中国', 'province': '上海市', 'city': [], 'district': '黄浦区',
                'township': '外滩街道', 'streetNumber': {'street': '中山东一路'},
            }}}).encode()
        self.send_response(200)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        raw = self.rfile.read(int(self.headers['Content-Length']))
        body = json.loads(raw)
        assert self.headers.get('Authorization') == 'Bearer ux-ai-secret'
        assert self.path == '/v1/chat/completions'
        system_prompt = body['messages'][0]['content']
        if '审核分类器' in system_prompt:
            with lock:
                ai_calls['moderation'] += 1
            reply = {'decision': 'passed', 'categories': [], 'reason': '安全通过'}
        else:
            with lock:
                ai_calls['classification'] += 1
            reply = {
                'category': 'scenery',
                'tags': ['海湾', '日落', '海湾'],
                'summary': '海边日落金色晚霞风景',
            }
        out = json.dumps(
            {'choices': [{'message': {'content': json.dumps(reply, ensure_ascii=False)}}]}
        ).encode()
        self.send_response(200)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(out)))
        self.end_headers()
        self.wfile.write(out)


def check_people(admin, outsider):
    who = client()
    request(admin, '/admin/users', 'POST', {'username': 'ux_faces', 'password': password}, 201)
    request(who, '/auth/login', 'POST', {'username': 'ux_faces', 'password': password})
    owner = request(who, '/me')[0]['user']['id']
    sql(f"UPDATE users SET moderation_exempt=TRUE WHERE id='{owner}'")
    smart = '/admin/smart-config'
    people = '/albums/smart/people'
    data = multipart_file(make_png(seed=73), 'group.png')

    # Recreate two distinct legacy rows with genuinely identical stored bytes.
    # Current live-upload deduplication otherwise returns the first image ID.
    source = request(who, '/images?private=true', 'POST', data, 201)[0]['id']
    sql(f"UPDATE images SET deleted_at=NOW() WHERE id='{source}'")
    copy = request(who, '/images?private=true', 'POST', data, 201)[0]['id']
    assert copy != source
    first, second = uuid.uuid4(), uuid.uuid4()
    vectors = [struct.pack('<128f', *(float(i in axes) for i in range(128))).hex()
               for axes in [(0,), (1,), (0, 1), ()]]
    sql(f"""
        BEGIN;
        UPDATE images SET deleted_at=NULL WHERE id='{source}';
        INSERT INTO face_scans(user_id,image_id,model_rev,status)
          VALUES('{owner}','{source}','yunet2023mar-sface2021dec-v1','completed');
        INSERT INTO image_faces(id,user_id,image_id,face_index,bbox,score,embedding,decision)
          VALUES('{first}','{owner}','{source}',0,ARRAY[0,.1,.4,.6],.98,decode('{vectors[0]}','hex'),'ignored'),
                ('{second}','{owner}','{source}',1,ARRAY[.5,.1,.4,.6],.8,decode('{vectors[1]}','hex'),'ignored');
        COMMIT;
    """)
    for expected in [1, 0]:
        assert request(who, '/albums/smart/backfill', 'POST', {'scope': 'people'})[0]['queued'] == expected
    for reset in ["status='failed',attempts=3", "status='completed',model_rev='old'"]:
        sql(f"UPDATE face_scans SET {reset} WHERE image_id='{copy}'")
        assert request(who, '/albums/smart/backfill', 'POST', {'scope': 'people'})[0]['queued'] == 1
    assert request(admin, smart, 'PATCH', {'face_enabled': True})[0]['face_enabled']
    path = f'/images/{copy}/faces'
    deadline = time.monotonic() + 15
    while not (detected := request(who, path)[0]):
        assert time.monotonic() < deadline, sql(f"SELECT status,error FROM face_scans WHERE image_id='{copy}'")
        time.sleep(.1)
    assert len(detected) == 2 and all(f['decision'] == 'auto' for f in detected)
    a, b = (f['person_id'] for f in detected)
    assert a != b and request(who, people)[0] == []
    assert len(request(who, people + '?include_singletons=true')[0]) == 2
    summary = request(who, '/albums/smart')[0]['people_summary']
    assert (summary['ready_count'], summary['singleton_count'], summary['pending_count']) == (0, 2, 0)
    request(outsider, path, expected=404)
    source_path = f'/images/{source}/faces'
    request(who, f'{source_path}/{first}', 'PATCH', {'action': 'assign', 'person_id': b}, 204)
    album, = request(who, people)[0]
    assert (album['cover_face_id'], album['image_count']) == (str(first), 2)
    cover = detected[1]['id']
    request(who, f'{people}/{b}', 'PATCH', {'name': '小夏', 'cover_face_id': cover}, 204)
    assert request(who, people)[0][0]['cover_face_id'] == cover
    for query in [{'q': '小夏'}, {'person_id': b}]:
        assert request(who, '/images?' + urllib.parse.urlencode(query))[0]['total'] == 2
    thumb = f'/faces/{cover}/thumbnail'
    png, headers = request(who, thumb, raw=True)
    assert struct.unpack('>II', png[16:24]) == (160, 160) and headers['Cache-Control'] == 'private, max-age=86400'
    request(outsider, thumb, expected=404, extra_headers={'If-None-Match': headers['ETag']})
    sql(f"UPDATE images SET moderation_status='review' WHERE id='{copy}'")
    request(who, thumb, expected=404, extra_headers={'If-None-Match': headers['ETag']})
    assert request(who, people)[0][0]['cover_face_id'] == str(first)

    request(who, f'{source_path}/{second}', 'PATCH', {'action': 'assign', 'person_id': b}, 409)
    request(who, f'{source_path}/{second}', 'PATCH', {'action': 'split', 'name': '独立'}, 204)
    request(who, f'{source_path}/{second}', 'PATCH', {'action': 'ignore'}, 204)
    request(who, f'{people}/{a}/merge', 'POST', {'target_id': b}, 204)
    request(who, f'{people}/{a}/merge', 'POST', {'target_id': b}, 404)
    assert request(who, path)[0][0]['decision'] == 'ignored'
    def center():
        return sql(f"SELECT sample_count,encode(sum_vec,'hex') FROM people WHERE id='{b}'").strip()
    assert center() == '2|' + vectors[2]
    new = request(who, '/images?private=true', 'POST', multipart_file(make_png(seed=74), 'new.png'), 201)[0]['id']
    assert sql(f"SELECT model_rev FROM face_scans WHERE image_id='{new}'").strip() == 'yunet2023mar-sface2021dec-v1'
    assert request(who, '/images/batch', 'POST', {'action': 'delete', 'ids': [copy, new]})[0]['processed'] == 2
    assert center() == '1|' + vectors[0]
    request(who, f'/images/{source}', 'DELETE', expected=204)
    assert center() == '0|' + vectors[3]
    assert request(who, people + '?include_singletons=true')[0] == []
    request(admin, smart, 'PATCH', {'face_enabled': False})


mock_server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), VisionMockHandler)
mock_thread = threading.Thread(target=mock_server.serve_forever, daemon=True)
mock_thread.start()

try:
    admin, alice, bob, anon = [client() for _ in range(4)]
    request(admin, '/auth/login', 'POST', {'username': 'admin', 'password': password})
    for uname, c in [('ux_alice', alice), ('ux_bob', bob)]:
        request(admin, '/admin/users', 'POST', {'username': uname, 'password': password}, 201)
        request(c, '/auth/login', 'POST', {'username': uname, 'password': password})
    alice_id = request(alice, '/me')[0]['user']['id']

    # =========================================================================
    # 1. 3-way concurrent uploads + half-packet content_hash reconciliation
    # =========================================================================
    cookie_req = urllib.request.Request(base + '/api/v1/images')
    next(
        h for h in alice.handlers if isinstance(h, urllib.request.HTTPCookieProcessor)
    ).cookiejar.add_cookie_header(cookie_req)
    alice_cookie = cookie_req.get_header('Cookie')

    def upload_with_cookie(idx):
        opener = urllib.request.build_opener()
        data = make_png(seed=100 + idx)
        req = urllib.request.Request(
            f'{base}/api/v1/images?expected_user_id={alice_id}',
            data=multipart_file(data, f'batch-{idx}.png'),
            headers={
                'Origin': base,
                'Cookie': alice_cookie,
                'Content-Type': 'multipart/form-data; boundary=ux-evo-boundary',
            },
            method='POST',
        )
        with opener.open(req, timeout=15) as resp:
            assert resp.status == 201
            return json.loads(resp.read())

    with concurrent.futures.ThreadPoolExecutor(max_workers=3) as pool:
        parallel_results = list(pool.map(upload_with_cookie, [1, 2, 3]))
    assert len({r['id'] for r in parallel_results}) == 3

    # Hold 1 partial upload stream: 2 sibling uploads STILL succeed (max_readers=3),
    # while content_hash lookup (write_owned) cleanly returns 503!
    parsed_base = urllib.parse.urlsplit(base)
    known_hash = hashlib.sha256(make_png(seed=101)).hexdigest()
    with socket.create_connection((parsed_base.hostname, parsed_base.port), timeout=15) as stalled:
        raw_hdr = (
            f'POST /api/v1/images HTTP/1.1\r\nHost: {parsed_base.netloc}\r\n'
            f'Origin: {base}\r\nCookie: {alice_cookie}\r\n'
            f'Content-Type: multipart/form-data; boundary=ux-evo-boundary\r\n'
            f'Content-Length: 12000\r\n\r\n--ux-evo-boundary\r\n'
        )
        stalled.sendall(raw_hdr.encode())
        time.sleep(0.15)
        # 2 concurrent uploads still pass immediately while 1 slot is held!
        with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
            extra = list(pool.map(upload_with_cookie, [4, 5]))
        assert len(extra) == 2
        t0 = time.monotonic()
        request(alice, f'/images?content_hash={known_hash}', expected=503)
        assert time.monotonic() - t0 < 13

    # =========================================================================
    # 2. Full-Mode Private Link Sharing (Burn-after-reading + Custom Views/TTL)
    # =========================================================================
    secret_png = make_png(seed=202)
    priv_img, _ = request(
        alice,
        '/images?private=true',
        'POST',
        multipart_file(secret_png, 'burn.png'),
        201,
    )
    assert priv_img['is_public'] is False
    request(anon, f"/i/{priv_img['id']}", expected=404, api_prefix=False)

    # 2a. Validation bounds
    request(alice, f"/images/{priv_img['id']}/shares", 'POST', {'ttl_seconds': 30}, 400)
    request(alice, f"/images/{priv_img['id']}/shares", 'POST', {'forever': True, 'max_views': 0}, 400)
    request(alice, f"/images/{priv_img['id']}/shares", 'POST', {'forever': True, 'read_mode': 'bogus'}, 400)

    # 2b. Burn-after-reading (`forever: true, max_views: 1, read_mode: 'confirm'`)
    burn_share, _ = request(
        alice,
        f"/images/{priv_img['id']}/shares",
        'POST',
        {'forever': True, 'max_views': 1, 'read_mode': 'confirm'},
        201,
    )
    assert burn_share['expires_at'] is None
    assert burn_share['max_views'] == 1 and burn_share['view_count'] == 0
    assert burn_share['read_mode'] == 'confirm'
    burn_path = urllib.parse.urlsplit(burn_share['url']).path

    # HEAD & multiple preview-bot GETs MUST NOT consume the 1 view!
    _, head_hdrs = request(anon, burn_path, method='HEAD', raw=True, api_prefix=False)
    assert 'text/html' in head_hdrs.get('Content-Type', '')
    for _ in range(3):
        html_bytes, get_hdrs = request(anon, burn_path, raw=True, api_prefix=False)
        assert b'id="view"' in html_bytes and '/consume'.encode() in html_bytes
        assert 'no-store' in (get_hdrs.get('Cache-Control') or '')
    assert request(alice, f"/images/{priv_img['id']}/shares")[0][0]['view_count'] == 0

    # Consume without Origin -> 403 CSRF guard, still unconsumed!
    request(
        anon,
        burn_path + '/consume',
        method='POST',
        expected=403,
        include_origin=False,
        api_prefix=False,
    )

    # 5 concurrent POST /consume requests -> strictly ONE 200 winner, FOUR 404s!
    def race_consume(_):
        return request(
            client(),
            burn_path + '/consume',
            method='POST',
            expected=None,
            raw=True,
            api_prefix=False,
        )

    with concurrent.futures.ThreadPoolExecutor(max_workers=5) as pool:
        outcomes = list(pool.map(race_consume, range(5)))
    winners = [body for status, body, _ in outcomes if status == 200]
    losers = [status for status, _, _ in outcomes if status == 404]
    assert len(winners) == 1 and winners[0] == secret_png
    assert len(losers) == 4
    # Burned share is now 404 on GET/HEAD and gone from active list!
    request(anon, burn_path, expected=404, api_prefix=False)
    request(anon, burn_path, method='HEAD', expected=404, api_prefix=False)
    assert request(alice, f"/images/{priv_img['id']}/shares")[0] == []

    # 2c. Direct embed mode with minute-level TTL + 2 max_views
    direct_share, _ = request(
        alice,
        f"/images/{priv_img['id']}/shares",
        'POST',
        {'ttl_seconds': 300, 'max_views': 2, 'read_mode': 'direct'},
        201,
    )
    direct_path = urllib.parse.urlsplit(direct_share['url']).path
    _, d_head = request(anon, direct_path, method='HEAD', raw=True, api_prefix=False)
    assert d_head.get('Content-Type') == 'image/png'
    # /consume is not valid for direct mode
    request(anon, direct_path + '/consume', method='POST', expected=404, api_prefix=False)
    # 2 direct GETs succeed, 3rd returns 404
    assert request(anon, direct_path, raw=True, api_prefix=False)[0] == secret_png
    assert request(alice, f"/images/{priv_img['id']}/shares")[0][0]['view_count'] == 1
    assert request(anon, direct_path, raw=True, api_prefix=False)[0] == secret_png
    request(anon, direct_path, expected=404, api_prefix=False)

    # =========================================================================
    # 3. Hierarchical Sub-Albums (5 levels, cycle guard, promotion on delete)
    # =========================================================================
    l1, _ = request(alice, '/albums', 'POST', {'name': '2026 摄影集'}, 201)
    # Root album omits parent_id to preserve exact Android JSON contract
    assert set(l1) == {'id', 'name', 'description'}
    l2, _ = request(alice, '/albums', 'POST', {'name': '华东行', 'parent_id': l1['id']}, 201)
    assert l2['parent_id'] == l1['id']
    l3, _ = request(alice, '/albums', 'POST', {'name': '上海外滩', 'parent_id': l2['id']}, 201)
    l4, _ = request(alice, '/albums', 'POST', {'name': '夜景机位', 'parent_id': l3['id']}, 201)
    l5, _ = request(alice, '/albums', 'POST', {'name': '长曝光精选', 'parent_id': l4['id']}, 201)

    # Depth > 5 rejected
    request(alice, '/albums', 'POST', {'name': '超深第6层', 'parent_id': l5['id']}, 400)
    # Self-parent & ancestor-into-descendant cycle rejected
    request(alice, f"/albums/{l1['id']}", 'PATCH', {'name': '2026 摄影集', 'parent_id': l1['id']}, 400)
    request(alice, f"/albums/{l1['id']}", 'PATCH', {'name': '2026 摄影集', 'parent_id': l4['id']}, 400)
    # Moving a 2-level subtree (l4->l5) under l4's sibling at depth 4 -> total 6 rejected
    l3_sub, _ = request(alice, '/albums', 'POST', {'name': '陆家嘴', 'parent_id': l3['id']}, 201)
    l4_sub, _ = request(alice, '/albums', 'POST', {'name': '高空视角', 'parent_id': l3_sub['id']}, 201)
    request(alice, f"/albums/{l4['id']}", 'PATCH', {'name': '夜景机位', 'parent_id': l4_sub['id']}, 400)
    # Foreign user album rejected
    bob_album, _ = request(bob, '/albums', 'POST', {'name': 'Bob 相册'}, 201)
    request(alice, '/albums', 'POST', {'name': '越权挂载', 'parent_id': bob_album['id']}, 400)

    # Put an image in l2, then delete l2 -> l3 promotes to l1, image becomes unarchived
    in_l2, _ = request(
        alice,
        f"/images?album_id={l2['id']}",
        'POST',
        multipart_file(make_png(seed=303), 'in-l2.png'),
        201,
    )
    request(alice, f"/albums/{l2['id']}", 'DELETE', expected=204)
    all_albums, _ = request(alice, '/albums')
    l3_after = next(a for a in all_albums if a['id'] == l3['id'])
    assert l3_after['parent_id'] == l1['id']
    img_after = request(alice, f"/images?ids={in_l2['id']}")[0]['items'][0]
    assert img_after['album_id'] is None

    # =========================================================================
    # 4. EXIF taken_at + Offline City Extraction vs strip_metadata=true
    # =========================================================================
    shanghai_png = make_png(
        seed=404, extra_chunks=(png_chunk(b'eXIf', build_shanghai_exif()),)
    )
    kept_exif, _ = request(
        alice,
        '/images?strip_metadata=false',
        'POST',
        multipart_file(shanghai_png, 'shanghai-trip.png'),
        201,
    )
    assert kept_exif['taken_at'] == '2024-05-20T05:14:00Z'
    assert kept_exif['location_name'] == '上海'

    stripped_png_data = make_png(
        seed=405, extra_chunks=(png_chunk(b'eXIf', build_shanghai_exif()),)
    )
    stripped_exif, _ = request(
        alice,
        '/images?strip_metadata=true',
        'POST',
        multipart_file(stripped_png_data, 'privacy-clean.png'),
        201,
    )
    assert stripped_exif['taken_at'] is None
    assert stripped_exif['location_name'] is None

    # Timeline buckets & date/location filters
    buckets, _ = request(alice, '/images/timeline-buckets?tz_offset_minutes=480')
    may20 = next((d for d in buckets['days'] if d['date'] == '2024-05-20'), None)
    assert may20 is not None and may20['count'] == 1 and may20['cover_id'] == kept_exif['id']

    by_date, _ = request(
        alice,
        '/images?sort=timeline&date_from=2024-05-20T00:00:00Z&date_to=2024-05-21T00:00:00Z',
    )
    assert [i['id'] for i in by_date['items']] == [kept_exif['id']]

    by_loc, _ = request(
        alice, f"/images?location={urllib.parse.quote('上海')}"
    )
    assert [i['id'] for i in by_loc['items']] == [kept_exif['id']]

    # =========================================================================
    # 5. Decoupled AI Smart Classification + Guard + Backfill + Manual Override
    # =========================================================================
    provider = {
        'base_url': f'http://127.0.0.1:{mock_server.server_port}/v1',
        'key': 'ux-ai-secret',
        'model': 'vision-test',
    }
    # 5a. Moderation ON, Classification OFF -> MUST NOT run classification or allow backfill!
    request(
        admin,
        '/admin/ai',
        'PATCH',
        {
            'generation': {'base_url': '', 'key': '', 'model': ''},
            'image_model': '',
            'moderation': provider,
            'moderation_enabled': True,
            'classification_enabled': False,
            'classification_use_moderation': True,
            'classification': {'base_url': '', 'key': '', 'model': ''},
            'before_publish': False,
            'daily_limit': 20,
            'concurrent_limit': 1,
            'ban_threshold': 5,
        },
        204,
    )
    smart_off, _ = request(alice, '/albums/smart')
    assert smart_off['ai_enabled'] is False
    assert any(loc['location'] == '上海' for loc in smart_off['locations'])
    request(alice, '/ai/classifications/backfill', 'POST', {}, 400)

    mod_only_img, _ = request(
        alice, '/images', 'POST', multipart_file(make_png(seed=501), 'mod-only.png'), 201
    )
    deadline = time.monotonic() + 12
    while ai_calls['moderation'] < 1 and time.monotonic() < deadline:
        time.sleep(0.2)
    assert ai_calls['moderation'] >= 1 and ai_calls['classification'] == 0

    # 5b. Turn Classification ON -> Backfill classifies existing images without touching moderation
    request(
        admin,
        '/admin/ai',
        'PATCH',
        {
            'generation': {'base_url': '', 'key': '', 'model': ''},
            'image_model': '',
            'moderation': {'base_url': provider['base_url'], 'key': '', 'model': provider['model']},
            'moderation_enabled': True,
            'classification_enabled': True,
            'classification_use_moderation': True,
            'classification': {'base_url': '', 'key': '', 'model': ''},
            'before_publish': False,
            'daily_limit': 20,
            'concurrent_limit': 1,
            'ban_threshold': 5,
        },
        204,
    )
    queued_res, _ = request(alice, '/ai/classifications/backfill', 'POST', {})
    assert queued_res['queued'] >= 6

    deadline = time.monotonic() + 20
    while time.monotonic() < deadline:
        smart_on, _ = request(alice, '/albums/smart')
        if smart_on['pending_count'] == 0 and any(
            c['category'] == 'scenery' for c in smart_on['categories']
        ):
            break
        time.sleep(0.25)
    else:
        raise AssertionError(f'AI classification worker did not finish: {smart_on}')

    assert smart_on['ai_enabled'] is True
    assert request(alice, '/me')[0]['user']['violation_count'] == 0

    # Search by AI category & Chinese semantic tag
    scenery_list, _ = request(alice, '/images?ai_category=scenery')
    assert scenery_list['total'] >= 6
    tag_search, _ = request(alice, f"/images?q={urllib.parse.quote('日落')}")
    assert tag_search['total'] >= 6
    assert '日落' in tag_search['items'][0]['ai_tags']

    # 5c. Manual classification override (including lazy content_hash backfill when NULL) + immunity to backfill
    sql(f"UPDATE images SET content_hash = NULL WHERE id = '{kept_exif['id']}'")
    request(
        alice,
        f"/images/{kept_exif['id']}/classification",
        'PATCH',
        {'category': 'architecture', 'tags': ['外滩', '历史建筑', '外滩']},
        204,
    )
    updated_item = request(alice, f"/images?ids={kept_exif['id']}")[0]['items'][0]
    assert updated_item['ai_category'] == 'architecture'
    assert updated_item['ai_status'] == 'manual'
    assert updated_item['ai_tags'] == ['外滩', '历史建筑']

    # Re-running backfill MUST NOT overwrite 'manual' status
    request(alice, '/ai/classifications/backfill', 'POST', {})
    still_manual = request(alice, f"/images?ids={kept_exif['id']}")[0]['items'][0]
    assert still_manual['ai_category'] == 'architecture' and still_manual['ai_status'] == 'manual'

    # Places backfill reads the retained bytes even on a pre-0013 image. An old
    # stripped original has no GPS, while a new explicit strip is never scanned.
    smart_cfg = '/admin/smart-config'
    request(alice, smart_cfg, expected=403)
    defaults = request(admin, smart_cfg)[0]['geocoder']
    assert defaults == {'enabled': False, 'provider': 'amap', 'base_url': '', 'key': '', 'key_set': False}
    assert sql(f"SELECT status,gps_lat IS NULL,gps_lon IS NULL FROM image_places WHERE image_id='{kept_exif['id']}'").strip() == 'offline_only|t|t'
    sql(f"DELETE FROM image_places WHERE image_id IN ('{kept_exif['id']}','{stripped_exif['id']}')")
    mock_url = f'http://127.0.0.1:{mock_server.server_port}'
    request(admin, smart_cfg, 'PATCH', {'geocoder': {
        'enabled': True, 'base_url': f'{mock_url}/denied', 'key': 'ux-geo-secret',
    }, 'face_config': {'enabled': False}}, 204)
    redacted = request(admin, smart_cfg)[0]
    assert redacted['geocoder']['key_set'] and redacted['geocoder']['key'] == ''
    assert redacted['face_config'] == {'enabled': False}
    request(admin, smart_cfg, 'PATCH', redacted, 204)
    request(admin, smart_cfg, 'PATCH', {'geocoder': {'base_url': mock_url}}, 400)

    def wait_place(image_id, wanted):
        deadline = time.monotonic() + 12
        while time.monotonic() < deadline:
            if sql(f"SELECT status FROM image_places WHERE image_id='{image_id}'").strip() == wanted:
                return
            time.sleep(0.1)
        raise AssertionError((image_id, wanted))

    def place_upload(seed, strip=False, latitude_seconds=48):
        data = make_png(seed=seed, extra_chunks=(png_chunk(b'eXIf', build_shanghai_exif(latitude_seconds)),))
        return request(alice, f'/images?strip_metadata={str(strip).lower()}', 'POST',
                       multipart_file(data, 'place.png'), 201)[0]['id']

    def rescan():
        return request(alice, '/albums/smart/backfill', 'POST', {'scope': 'places'})[0]['queued']

    private_id = place_upload(411, strip=True)
    assert rescan() == 2
    wait_place(stripped_exif['id'], 'no_gps')
    wait_place(kept_exif['id'], 'failed')
    assert sql(f"SELECT attempts,error LIKE '%403%' FROM image_places WHERE image_id='{kept_exif['id']}'").strip() == '1|t'
    assert geocoder_calls == [('/denied/v3/geocode/regeo', '121.478411,31.228057')]
    request(admin, smart_cfg, 'PATCH', {'geocoder': {'base_url': mock_url, 'key': 'ux-geo-secret'}}, 204)
    assert rescan() == 1
    other_id = place_upload(412)
    wait_place(kept_exif['id'], 'completed')
    wait_place(other_id, 'completed')
    assert rescan() == 0
    assert geocoder_calls[1:] == [('/v3/geocode/regeo', '121.478411,31.228057')]
    assert sql(f"SELECT count(*) FROM image_places WHERE image_id IN ('{kept_exif['id']}','{other_id}') AND gps_lat IS NULL AND gps_lon IS NULL").strip() == '2'
    assert sql(f"SELECT status FROM image_places WHERE image_id='{private_id}' AND gps_lat IS NULL AND gps_lon IS NULL AND city IS NULL AND place_path IS NULL").strip() == 'stripped'
    assert sql(f"SELECT count(*) FROM geo_cache WHERE provider_profile='amap:{mock_url}' AND lat_cell=62460 AND lon_cell=242948 AND expires_at>now()+interval '89 days'").strip() == '1'

    def drill(who, **query):
        return request(who, '/albums/smart/places?' + urllib.parse.urlencode(query))[0]

    def images_by(**query):
        return request(alice, '/images?' + urllib.parse.urlencode(query))[0]

    expected_ids = {kept_exif['id'], other_id}
    sql(f"UPDATE images SET moderation_status='review' WHERE id='{kept_exif['id']}'")
    for filters, name, path, children in [
        ({}, '上海市', '上海市', 1),
        ({'city': '上海市'}, '黄浦区', '上海市/黄浦区', 1),
        ({'city': '上海市', 'district': '黄浦区'}, '外滩街道', '上海市/黄浦区/外滩街道', 0),
    ]:
        assert drill(alice, **filters) == [dict(name=name, place_path=path, count=2,
                                               child_count=children, cover_id=other_id)]
        assert drill(bob, **filters) == []
        assert {i['id'] for i in images_by(place_path=path)['items']} == expected_ids
    for partial in ['上海市/黄浦', '上海市/%', '上海市/_']:
        assert images_by(place_path=partial)['total'] == 0
    assert {i['id'] for i in images_by(q='外滩街道')['items']} == expected_ids
    assert all(i['location_name'] == '上海市 · 黄浦区 · 外滩街道'
               for i in images_by(place_path='上海市')['items'])
    summary = request(alice, '/albums/smart')[0]
    assert summary['places_summary'] == {'cities': drill(alice), 'pending_count': 0, 'geocoder_enabled': True}
    assert summary['locations'][0]['location'] == '上海市 · 黄浦区 · 外滩街道'
    request(admin, smart_cfg, 'PATCH', {'geocoder': {'provider': 'nominatim'}}, 204)
    nominatim_ids = [place_upload(413), place_upload(414, latitude_seconds=54)]
    for image_id in nominatim_ids:
        wait_place(image_id, 'completed')
    assert len(nominatim_calls) == 2 and nominatim_calls[1][0] - nominatim_calls[0][0] >= 1
    assert sorted(round(lat, 6) for _, lat, _ in nominatim_calls) == [31.23, 31.231667]
    assert all(abs(lon - 121.47388889) < 1e-7 for _, _, lon in nominatim_calls)
    assert {i['id'] for i in images_by(place_path='上海市/黄浦区')['items']} == expected_ids
    request(admin, smart_cfg, 'PATCH', {'geocoder': {'enabled': False, 'provider': 'amap', 'base_url': ''}}, 204)
    check_people(admin, bob)

    print(
        f'PASS {checks} UX Evolution HTTP/DB/AI checks: 3-way upload gate, burn-after-reading atomic consume, '
        '5-level sub-albums, EXIF city/timeline buckets, AI smart albums, places, and face governance!'
    )
finally:
    mock_server.shutdown()
    mock_server.server_close()
