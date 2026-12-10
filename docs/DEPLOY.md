# 部署 PicCove 到 HTTPS 站点

以下示例将 `img.example.com` 解析到示例公网地址 `203.0.113.10`。部署时替换为自己的域名、服务器地址及证书路径。宿主机 Nginx 或 OpenResty 负责 HTTPS，PicCove 的 Web 服务只监听 `127.0.0.1:18081`，由它将请求转发给 API。

## 安装与站点入口

在 Linux `x86_64` 或 `aarch64` 主机上，直接运行零参数引导命令可进入中文交互 `setup` 向导（缺 Docker 时支持自动通过官方源安装，宿主机挂载有独立大容量数据盘如 `/data` 时会自动探测并推荐将原图与媒体单独存放在挂载盘）：

```sh
curl -fsSL https://raw.githubusercontent.com/dovetaill/PicCove/main/scripts/install-server.sh | sudo sh
```

非交互安装可通过 `--data-dir /data/piccove/storage` 显式指定宿主机图片数据目录（程序与配置仍在 `/opt/piccove`）；已上线实例也可随时通过 `sudo piccovectl config --data-dir /data/piccove/storage` 在线无损切换数据盘。

### 模式 A：宿主机受管 HTTPS（推荐全新服务器）

若本机 80/443 未被其他非 Nginx 进程或同名站点占用，可使用 `--domain` 自动安装/检查宿主机 Nginx、写入流式反代配置、通过纯 Rust ACME 签发 Let's Encrypt 证书并注册每 12 小时自动续期任务：

```sh
# HTTP-01 验证（需域名直连本机并开放 TCP 80/443，未开启 CDN 代理）
curl -fsSL https://raw.githubusercontent.com/dovetaill/PicCove/main/scripts/install-server.sh | sudo sh -s -- --non-interactive --domain img.example.com

# Cloudflare DNS-01 验证（推荐开启 Cloudflare CDN / 小黄云时使用；直接传入 Token 自动生成 0600 受管凭据文件）
curl -fsSL https://raw.githubusercontent.com/dovetaill/PicCove/main/scripts/install-server.sh | sudo sh -s -- --non-interactive --domain img.example.com --cloudflare-token <你的Cloudflare_API_Token>
```

已安装实例后续如需将 HTTP-01 切换为 Cloudflare DNS-01，或更换 Cloudflare API Token，无需重装：直接运行 `sudo piccovectl` 选择 `s. HTTPS 模式与 Cloudflare 密钥`（明文回显便于核对），或执行 `sudo piccovectl https --cloudflare-token <新Token>`。

### 模式 B：接入已有反向代理（1Panel / Caddy / OpenResty / Cloudflare Tunnel）

若服务器已有现成反向代理，使用 `--origin`（或 `--domain img.example.com --external-proxy`）仅在回环口监听：

```sh
curl -fsSL https://raw.githubusercontent.com/dovetaill/PicCove/main/scripts/install-server.sh | sudo sh -s -- --non-interactive --origin https://img.example.com --port 18081
sudo piccovectl health
```

浏览器与 Android 使用同一个 Origin `https://img.example.com`。请保存安装终端一次性显示的初始管理员密码，首次登录后可在「账号设置」修改。日常启停和升级见[运维说明](OPERATIONS.md)。

## 宿主机 Nginx 或 OpenResty

将下列配置合入该域名的站点。已有 HTTPS 站点可复用现有监听、证书及续期配置。每个 `proxy_pass` 都保留完整请求路径，`/s/` 同时承接单图、确认查看和相册分享。

```nginx
server {
    listen 80;
    server_name img.example.com;
    return 301 https://img.example.com$request_uri;
}

server {
    listen 443 ssl;
    server_name img.example.com;
    ssl_certificate     /etc/letsencrypt/live/img.example.com/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/img.example.com/privkey.pem;

    client_max_body_size 0;
    proxy_http_version 1.1;
    proxy_set_header Connection "";
    proxy_set_header Host $http_host;
    proxy_set_header Origin $http_origin;
    proxy_set_header X-Real-IP $remote_addr;
    proxy_set_header X-Forwarded-Proto $scheme;

    location /api/ {
        proxy_request_buffering off;
        proxy_buffering off;
        proxy_read_timeout 3600s;
        proxy_send_timeout 3600s;
        proxy_pass http://127.0.0.1:18081;
    }
    location /i/ {
        proxy_buffering off;
        proxy_read_timeout 3600s;
        proxy_send_timeout 3600s;
        proxy_pass http://127.0.0.1:18081;
    }
    location /s/ {
        access_log off;
        proxy_buffering off;
        proxy_read_timeout 3600s;
        proxy_send_timeout 3600s;
        proxy_pass http://127.0.0.1:18081;
    }
    location ~ ^/(?!(?i:api|i|s|assets|app|auth|login|register)/)([A-Za-z0-9_-]+/[A-Za-z0-9._/-]+\.[A-Za-z0-9]+)$ {
        proxy_buffering off;
        proxy_read_timeout 3600s;
        proxy_send_timeout 3600s;
        proxy_pass http://127.0.0.1:18081;
    }
    location / {
        proxy_pass http://127.0.0.1:18081;
    }
}
```

若需为 HTTP-01 续期保留验证路径，请沿用站点现有的 ACME 处理方式。确认所有外部请求都经受信任的代理、且入口会覆盖访客提供的 `X-Real-IP` 后，可在安装配置中启用 `PICCOVE_TRUST_PROXY=true`。检查配置时使用隔离的非特权测试环境，按现有站点的方式平滑重载。

通过公网域名检查首页、完整 JS/CSS 响应和 `/api/health`。用测试账号上传一张图片，确认私有原图需要登录，再用独立浏览器查看主动生成的分享链接。阅后即焚链接应先显示确认页。

## 容器连接宿主机 AI 网关

API 容器中的 `127.0.0.1` 指向容器自己。若 AI 上游位于宿主机，可在安装目录创建 `compose.override.yml`，为 API 配置网关别名：

```yaml
services:
  api:
    extra_hosts:
      - "host.docker.internal:host-gateway"
```

在该安装目录执行 `docker compose up -d api` 使映射生效。上游需监听容器可以访问的宿主机网桥地址和端口。然后在后台 AI 设置中填写示例地址 `http://host.docker.internal:8080/v1`、模型及对应凭据，使用模型列表或一次测试请求确认连通性。覆盖文件只保存主机映射，升级时随本实例配置保留。
