"""End-to-end HTTP + PostgreSQL verification for PicCove v0.6 Phase 1 capabilities:
- 30-day Recycle Bin (soft-delete, quota retention, owner thumb preview, restore, purge, empty, settings)
- Many-to-many virtual albums (album_items) & scene split (album / hosting / both + API token default_scene)
- Zero-temp-file streaming STORE ZIP download (multi-select, album, shared album, filename dedup, CRC32)
- Password-protected image & album shares (unlock cookie, view_count preservation while locked, allow_download)
- Structured Camera EXIF extraction, strip_metadata=true guard, backfill, metadata editing & 90-degree rotation
"""
import hashlib
import http.cookiejar
import io
import json
import os
import struct
import subprocess
import urllib.error
import urllib.parse
import urllib.request
import zipfile
import zlib

assert os.geteuid() != 0, 'Run v06_foundation_http.py as non-root'
base = os.environ['PICCOVE_TEST_URL']
db = urllib.parse.urlsplit(os.environ['PICCOVE_TEST_DATABASE_URL'])
assert base.startswith('http://127.0.0.1:')
assert db.hostname == '127.0.0.1' and db.path.startswith('/piccove_ux_')
password = os.environ['PICCOVE_TEST_ADMIN_PASSWORD']
checks = 0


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
    api_prefix=True,
):
    global checks
    headers = {'Origin': base}
    if extra_headers:
        headers.update(extra_headers)
    if isinstance(body, dict):
        body = json.dumps(body).encode()
        headers['Content-Type'] = 'application/json'
    elif isinstance(body, bytes):
        headers.setdefault(
            'Content-Type', 'multipart/form-data; boundary=v06-boundary'
        )
    full_url = base + ('/api/v1' + path if api_prefix else path)
    req = urllib.request.Request(full_url, data=body, headers=headers, method=method)
    try:
        response = who.open(req, timeout=20)
    except urllib.error.HTTPError as err:
        response = err
    data = response.read()
    assert response.status == expected, (
        method,
        path,
        response.status,
        expected,
        data[:500],
    )
    checks += 1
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
        'PGDATABASE': db.path.lstrip('/'),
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
        + struct.pack('!I', zlib.crc32(kind + payload) & 0xFFFFFFFF)
    )


def make_png(width=12, height=8, seed=1, extra_chunks=()):
    rows = []
    for y in range(height):
        row = bytearray([0])
        for x in range(width):
            row.extend(((seed * 31 + x * 17) & 0xFF, (seed * 13 + y * 29) & 0xFF, (seed + x + y) & 0xFF))
        rows.append(bytes(row))
    ihdr = struct.pack('!IIBBBBB', width, height, 8, 2, 0, 0, 0)
    return (
        b'\x89PNG\r\n\x1a\n'
        + png_chunk(b'IHDR', ihdr)
        + b''.join(extra_chunks)
        + png_chunk(b'IDAT', zlib.compress(b''.join(rows)))
        + png_chunk(b'IEND', b'')
    )


def make_camera_exif_tiff():
    # Big-endian ("MM") TIFF with IFD0 (Make, Model, ExifIFD) and ExifIFD (ExposureTime, FNumber, ISO, FocalLength, FocalLength35mm, LensModel)
    buf = bytearray(b'MM\x00*\x00\x00\x00\x08')
    # IFD0 at offset 8: 3 entries -> 2 + 3*12 + 4 = 42 bytes -> next offset = 50
    ifd0_count = 3
    data_cursor = 8 + 2 + ifd0_count * 12 + 4
    make_bytes = b'Sony\x00'
    model_bytes = b'ILCE-7RM5\x00'
    make_off = data_cursor
    data_cursor += len(make_bytes)
    model_off = data_cursor
    data_cursor += len(model_bytes)
    if data_cursor % 2:
        data_cursor += 1
    exif_ifd_off = data_cursor

    buf.extend(struct.pack('!H', ifd0_count))
    buf.extend(struct.pack('!HHII', 0x010F, 2, len(make_bytes), make_off))
    buf.extend(struct.pack('!HHII', 0x0110, 2, len(model_bytes), model_off))
    buf.extend(struct.pack('!HHII', 0x8769, 4, 1, exif_ifd_off))
    buf.extend(struct.pack('!I', 0))
    buf.extend(make_bytes)
    buf.extend(model_bytes)
    while len(buf) < exif_ifd_off:
        buf.append(0)

    # ExifIFD: 6 entries -> 2 + 6*12 + 4 = 78 bytes
    exif_count = 6
    ext_cursor = exif_ifd_off + 2 + exif_count * 12 + 4
    exp_off = ext_cursor
    ext_cursor += 8
    fnum_off = ext_cursor
    ext_cursor += 8
    focal_off = ext_cursor
    ext_cursor += 8
    lens_bytes = b'FE 24-70mm F2.8 GM II\x00'
    lens_off = ext_cursor

    buf.extend(struct.pack('!H', exif_count))
    buf.extend(struct.pack('!HHII', 0x829A, 5, 1, exp_off))  # 1/250
    buf.extend(struct.pack('!HHII', 0x829D, 5, 1, fnum_off))  # f/2.8
    buf.extend(struct.pack('!HHIHH', 0x8827, 3, 1, 400, 0))  # ISO 400
    buf.extend(struct.pack('!HHII', 0x920A, 5, 1, focal_off))  # 50mm
    buf.extend(struct.pack('!HHIHH', 0xA405, 3, 1, 50, 0))  # 50mm eq
    buf.extend(struct.pack('!HHII', 0xA434, 2, len(lens_bytes), lens_off))
    buf.extend(struct.pack('!I', 0))
    buf.extend(struct.pack('!II', 1, 250))
    buf.extend(struct.pack('!II', 28, 10))
    buf.extend(struct.pack('!II', 500, 10))
    buf.extend(lens_bytes)
    return bytes(buf)


def make_two_frame_gif():
    header_1x1 = b'GIF89a' + struct.pack('<HHBBB', 1, 1, 0x80, 0, 0) + b'\x10\x20\x30\xe0\xf0\xff'
    frame1 = b'\x21\xf9\x04\x00\x05\x00\x00\x00\x2c\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02\x44\x01\x00'
    frame2 = b'\x21\xf9\x04\x00\x05\x00\x00\x00\x2c\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02\x4c\x01\x00'
    return header_1x1 + frame1 + frame2 + b'\x3b'


def multipart_file(raw_bytes, filename='photo.png', content_type='image/png'):
    return (
        f'--v06-boundary\r\nContent-Disposition: form-data; name="file"; filename="{filename}"\r\n'
        f'Content-Type: {content_type}\r\n\r\n'
    ).encode() + raw_bytes + b'\r\n--v06-boundary--\r\n'


admin, user, bob, anon = client(), client(), client(), client()
request(admin, '/auth/login', 'POST', {'username': 'admin', 'password': password})
for uname in ('v06_alice', 'v06_bob'):
    request(admin, '/admin/users', 'POST', {'username': uname, 'password': password}, 201)
request(user, '/auth/login', 'POST', {'username': 'v06_alice', 'password': password})
request(bob, '/auth/login', 'POST', {'username': 'v06_bob', 'password': password})

# ==============================================================================
# 1. Settings trash_retention_days + 30-Day Recycle Bin lifecycle
# ==============================================================================
st, _ = request(anon, '/settings')
assert st['trash_retention_days'] == 30
request(admin, '/settings', 'PATCH', {'trash_retention_days': 0}, 400)
request(admin, '/settings', 'PATCH', {'trash_retention_days': 366}, 400)
request(admin, '/settings', 'PATCH', {'trash_retention_days': 15}, 204)
assert request(anon, '/settings')[0]['trash_retention_days'] == 15
request(admin, '/settings', 'PATCH', {'trash_retention_days': 30}, 204)

alb_main, _ = request(user, '/albums', 'POST', {'name': '家庭回忆'}, 201)
alb_second, _ = request(user, '/albums', 'POST', {'name': '精选壁纸'}, 201)

img_trash_bytes = make_png(16, 12, seed=201)
img_trash, _ = request(
    user,
    f"/images?album_id={alb_main['id']}",
    'POST',
    multipart_file(img_trash_bytes, 'recycle-me.png'),
    201,
)
assert img_trash['album_ids'] == [alb_main['id']]
used_before = request(user, '/me')[0]['used_bytes']
assert used_before >= img_trash['size_bytes']

# Move to Recycle Bin
request(user, f"/images/{img_trash['id']}/trash", 'POST', {}, 204)
request(user, f"/images/{img_trash['id']}/trash", 'POST', {}, 404)

# Hidden from active gallery, albums, and public /i/ link, while quota is retained
assert all(i['id'] != img_trash['id'] for i in request(user, '/images')[0]['items'])
assert next(a for a in request(user, '/albums')[0] if a['id'] == alb_main['id'])['image_count'] == 0
direct_path = urllib.parse.urlsplit(img_trash['url']).path
thumb_path = urllib.parse.urlsplit(img_trash['thumbnail_url']).path
request(anon, direct_path, 'GET', expected=404, raw=True, api_prefix=False)
request(user, direct_path, 'GET', expected=404, raw=True, api_prefix=False)
request(anon, thumb_path, 'GET', expected=404, raw=True, api_prefix=False)
# Owner can still preview thumbnail inside /app/trash!
owner_thumb, _ = request(user, thumb_path, 'GET', expected=200, raw=True, api_prefix=False)
assert owner_thumb.startswith(b'\x89PNG')
assert request(user, '/me')[0]['used_bytes'] == used_before

trash_page, _ = request(user, '/trash')
assert trash_page['total'] == 1 and trash_page['trash_bytes'] == img_trash['size_bytes']
assert trash_page['items'][0]['id'] == img_trash['id'] and trash_page['items'][0]['purge_at']

# Restore from Recycle Bin -> back in gallery, album, and public /i/ link!
res_restore, _ = request(user, '/trash/restore', 'POST', {'ids': [img_trash['id']]})
assert res_restore == {'processed': 1, 'skipped': 0}
assert request(user, '/trash')[0]['total'] == 0
assert any(i['id'] == img_trash['id'] for i in request(user, '/images')[0]['items'])
assert next(a for a in request(user, '/albums')[0] if a['id'] == alb_main['id'])['image_count'] == 1
assert request(anon, direct_path, 'GET', expected=200, raw=True, api_prefix=False)[0] == img_trash_bytes

# Batch trash + purge + empty trash
img_p1, _ = request(user, '/images', 'POST', multipart_file(make_png(10, 10, seed=202), 'p1.png'), 201)
img_p2, _ = request(user, '/images', 'POST', multipart_file(make_png(10, 10, seed=203), 'p2.png'), 201)
res_btrash, _ = request(user, '/images/batch', 'POST', {'ids': [img_p1['id'], img_p2['id']], 'action': 'trash'})
assert res_btrash == {'processed': 2, 'skipped': 0}
res_purge, _ = request(user, '/trash/purge', 'POST', {'ids': [img_p1['id']]})
assert res_purge == {'processed': 1, 'skipped': 0}
res_empty, _ = request(user, '/trash', 'DELETE')
assert res_empty['deleted'] == 1
assert request(user, '/trash')[0]['total'] == 0
assert request(user, '/me')[0]['used_bytes'] == used_before

# ==============================================================================
# 2. Many-to-Many Virtual Albums (album_items) & Dual Scene Split
# ==============================================================================
request(
    user,
    f"/images/{img_trash['id']}",
    'PATCH',
    {'album_ids': [alb_main['id'], alb_second['id']], 'scene': 'album'},
    204,
)
albums_now, _ = request(user, '/albums')
assert next(a for a in albums_now if a['id'] == alb_main['id'])['image_count'] == 1
assert next(a for a in albums_now if a['id'] == alb_second['id'])['image_count'] == 1
assert len(request(user, f"/images?album_id={alb_main['id']}")[0]['items']) == 1
assert len(request(user, f"/images?album_id={alb_second['id']}")[0]['items']) == 1
assert request(user, '/images?scene=hosting')[0]['items'] == []
assert len(request(user, '/images?scene=album')[0]['items']) == 1

# API Token with default_scene='hosting'
tok, _ = request(
    user,
    '/me/tokens',
    'POST',
    {'name': 'PicGo Hosting', 'default_scene': 'hosting', 'current_password': password},
    201,
)
assert tok['default_scene'] == 'hosting'
host_img_bytes = make_png(14, 14, seed=204)
host_img, _ = request(
    anon,
    '/images',
    'POST',
    multipart_file(host_img_bytes, 'dup.png'),
    201,
    extra_headers={'Authorization': f"Bearer {tok['token']}"},
)
assert host_img['scene'] == 'hosting'
assert [i['id'] for i in request(user, '/images?scene=hosting')[0]['items']] == [host_img['id']]

# Batch add_album + remove_album + delete primary album fallback
request(
    user,
    '/images/batch',
    'POST',
    {'ids': [host_img['id']], 'action': 'add_album', 'album_id': alb_second['id']},
)
assert next(a for a in request(user, '/albums')[0] if a['id'] == alb_second['id'])['image_count'] == 2
request(
    user,
    '/images/batch',
    'POST',
    {'ids': [host_img['id']], 'action': 'remove_album', 'album_id': alb_second['id']},
)
assert next(a for a in request(user, '/albums')[0] if a['id'] == alb_second['id'])['image_count'] == 1

# Deleting alb_main promotes img_trash.album_id to alb_second seamlessly!
request(user, f"/albums/{alb_main['id']}", 'DELETE', expected=204)
refreshed_item = next(i for i in request(user, '/images')[0]['items'] if i['id'] == img_trash['id'])
assert refreshed_item['album_id'] == alb_second['id'] and refreshed_item['album_ids'] == [alb_second['id']]

# ==============================================================================
# 3. Zero-Temp-File Streaming STORE ZIP Download
# ==============================================================================
dup2_bytes = make_png(14, 14, seed=205)
dup2, _ = request(
    user,
    f"/images?album_id={alb_second['id']}",
    'POST',
    multipart_file(dup2_bytes, 'dup.png'),
    201,
)
zip_raw, zip_hdrs = request(
    user,
    '/images/download-zip',
    'POST',
    {'ids': [host_img['id'], dup2['id']]},
    200,
    raw=True,
)
assert 'application/zip' in (zip_hdrs.get('Content-Type') or '')
with zipfile.ZipFile(io.BytesIO(zip_raw)) as zf:
    assert zf.testzip() is None
    infos = zf.infolist()
    assert len(infos) == 2
    names = {info.filename for info in infos}
    assert names == {'dup.png', 'dup (2).png'}
    for info in infos:
        assert info.compress_type == zipfile.ZIP_STORED
        assert (info.flag_bits & 0x0008) == 0, 'Must not combine STORE with bit 3 Data Descriptor'
        assert (info.flag_bits & 0x0800) != 0, 'UTF-8 flag bit 11 must be set'
    extracted_payloads = {zf.read(n) for n in names}
    assert extracted_payloads == {host_img_bytes, dup2_bytes}

alb_zip_raw, _ = request(user, f"/albums/{alb_second['id']}/download-zip", 'GET', expected=200, raw=True)
with zipfile.ZipFile(io.BytesIO(alb_zip_raw)) as zf:
    assert zf.testzip() is None and len(zf.namelist()) == 2

# ==============================================================================
# 4. Password-Protected Image & Album Shares + allow_download Gate
# ==============================================================================
request(user, f"/images/{dup2['id']}/shares", 'POST', {'ttl_hours': 24, 'password': '123'}, 400)
pwd_img_share, _ = request(
    user,
    f"/images/{dup2['id']}/shares",
    'POST',
    {'ttl_hours': 24, 'max_views': 1, 'read_mode': 'confirm', 'password': 'pass1234', 'allow_download': False},
    201,
)
assert pwd_img_share['has_password'] is True and pwd_img_share['allow_download'] is False
img_share_path = urllib.parse.urlsplit(pwd_img_share['url']).path

# Visiting locked share renders HTML password prompt WITHOUT consuming max_views=1!
locked_Visitor = client()
prompt_html, _ = request(locked_Visitor, img_share_path, 'GET', expected=200, raw=True, api_prefix=False)
assert '提取密码'.encode() in prompt_html or '密码'.encode() in prompt_html
request(locked_Visitor, img_share_path + '/consume', 'POST', {}, expected=403, raw=True, api_prefix=False)
request(locked_Visitor, img_share_path + '/unlock', 'POST', {'password': 'wrong'}, expected=403, api_prefix=False)
request(locked_Visitor, img_share_path + '/unlock', 'POST', {'password': 'pass1234'}, expected=204, api_prefix=False)

# Now unlocked: confirm page omits download button, consume delivers exact bytes once!
unlocked_html, _ = request(locked_Visitor, img_share_path, 'GET', expected=200, raw=True, api_prefix=False)
assert b'download=' not in unlocked_html
consumed_bytes, _ = request(locked_Visitor, img_share_path + '/consume', 'POST', {}, expected=200, raw=True, api_prefix=False)
assert consumed_bytes == dup2_bytes
request(locked_Visitor, img_share_path, 'GET', expected=404, raw=True, api_prefix=False)

# Password-protected album share with ZIP download vs download-disabled share
alb_share_dl, _ = request(
    user,
    f"/albums/{alb_second['id']}/shares",
    'POST',
    {'ttl_hours': 24, 'password': 'album99', 'allow_download': True},
    201,
)
alb_share_nodl, _ = request(
    user,
    f"/albums/{alb_second['id']}/shares",
    'POST',
    {'ttl_hours': 24, 'allow_download': False},
    201,
)
assert alb_share_dl['has_password'] is True and alb_share_dl['allow_download'] is True
assert alb_share_nodl['has_password'] is False and alb_share_nodl['allow_download'] is False

dl_path = urllib.parse.urlsplit(alb_share_dl['url']).path
nodl_path = urllib.parse.urlsplit(alb_share_nodl['url']).path

visitor_a = client()
locked_alb_html, _ = request(visitor_a, dl_path, 'GET', expected=200, raw=True, api_prefix=False)
assert f'/thumb/{dup2["id"]}'.encode() not in locked_alb_html
request(visitor_a, f"{dl_path}/thumb/{dup2['id']}", 'GET', expected=403, raw=True, api_prefix=False)
request(visitor_a, f'{dl_path}/download-zip', 'GET', expected=403, raw=True, api_prefix=False)
request(visitor_a, f'{dl_path}/unlock', 'POST', {'password': 'album99'}, expected=204, api_prefix=False)
open_alb_html, _ = request(visitor_a, dl_path, 'GET', expected=200, raw=True, api_prefix=False)
assert b'download-zip' in open_alb_html
shared_zip, _ = request(visitor_a, f'{dl_path}/download-zip', 'GET', expected=200, raw=True, api_prefix=False)
with zipfile.ZipFile(io.BytesIO(shared_zip)) as zf:
    assert zf.testzip() is None and len(zf.namelist()) == 2

visitor_b = client()
nodl_html, _ = request(visitor_b, nodl_path, 'GET', expected=200, raw=True, api_prefix=False)
assert b'download-zip' not in nodl_html
request(visitor_b, f'{nodl_path}/download-zip', 'GET', expected=403, raw=True, api_prefix=False)

# ==============================================================================
# 5. Camera EXIF Extraction, Strip Guard, Backfill, Metadata Edit & 90° Rotation
# ==============================================================================
exif_png = make_png(24, 10, seed=206, extra_chunks=(png_chunk(b'eXIf', make_camera_exif_tiff()),))
cam_img, _ = request(user, '/images', 'POST', multipart_file(exif_png, 'camera.png'), 201)
assert cam_img['exif_meta'] == {
    'make': 'Sony',
    'model': 'ILCE-7RM5',
    'lens_model': 'FE 24-70mm F2.8 GM II',
    'focal_length': 50.0,
    'focal_length_35mm': 50,
    'f_number': 2.8,
    'exposure_time': '1/250',
    'iso': 400,
}

stripped_cam, _ = request(
    user,
    '/images?strip_metadata=true',
    'POST',
    multipart_file(make_png(18, 12, seed=207, extra_chunks=(png_chunk(b'eXIf', make_camera_exif_tiff()),)), 'clean.png'),
    201,
)
assert stripped_cam['exif_meta'] is None

# Clear exif_meta in DB and verify scope='exif' backfill restores it only on unstripped image
sql(f"UPDATE images SET exif_meta = NULL WHERE id = '{cam_img['id']}'")
bf, _ = request(user, '/albums/smart/backfill', 'POST', {'scope': 'exif'})
assert bf['queued'] >= 1
restored_cam = next(i for i in request(user, '/images')[0]['items'] if i['id'] == cam_img['id'])
assert restored_cam['exif_meta']['model'] == 'ILCE-7RM5'

# Metadata editing (taken_at + location_name)
request(
    user,
    f"/images/{cam_img['id']}",
    'PATCH',
    {'taken_at': '2026-06-15T08:30:00Z', 'location_name': '杭州西湖'},
    204,
)
edited_cam = next(i for i in request(user, '/images')[0]['items'] if i['id'] == cam_img['id'])
assert edited_cam['location_name'] == '杭州西湖' and edited_cam['taken_at'].startswith('2026-06-15T08:30:00')

# 90-degree rotation preserves dated URL, swaps dimensions, and updates ETag!
orig_path = urllib.parse.urlsplit(cam_img['url']).path
_, orig_hdrs = request(anon, orig_path, 'GET', expected=200, raw=True, api_prefix=False)
orig_etag = orig_hdrs.get('ETag')
assert orig_etag

rotated, _ = request(user, f"/images/{cam_img['id']}/rotate", 'POST', {'direction': 'cw'})
assert rotated['width'] == 10 and rotated['height'] == 24
assert rotated['url'] == cam_img['url']
rot_bytes, rot_hdrs = request(
    anon,
    orig_path,
    'GET',
    expected=200,
    raw=True,
    extra_headers={'If-None-Match': orig_etag},
    api_prefix=False,
)
assert rot_hdrs.get('ETag') != orig_etag
assert struct.unpack('!II', rot_bytes[16:24]) == (10, 24)

# Multi-frame animated GIF rotation is explicitly rejected without silent frame loss
anim_img, _ = request(
    user,
    '/images',
    'POST',
    multipart_file(make_two_frame_gif(), 'anim.gif', 'image/gif'),
    201,
)
request(user, f"/images/{anim_img['id']}/rotate", 'POST', {'direction': 'cw'}, 400)

print(f'PASS {checks} PicCove v0.6 Phase 1 HTTP/DB/ZIP/EXIF/Share/Rotate checks!')
