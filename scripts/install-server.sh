#!/bin/sh
# Only the verified release CLI touches the installation.
set -eu
die() { echo "$*" >&2; exit 1; }
case ${1:-} in
    help|--help|-h)
        cat <<'HELP'
零参数运行 sh install-server.sh 进入中文 setup 向导。
自动化安装：sh install-server.sh --non-interactive --origin https://你的域名
--domain 域名 自动配置宿主机 Nginx、HTTPS 443 与每 12 小时证书检查。默认使用 HTTP-01，开启 Cloudflare CDN 时可加 --cloudflare-token <Token>（自动创建 0600 受管凭据文件，或使用 --dns-cloudflare 凭据文件）改用 DNS-01。
--origin URL 或 --domain 域名 --external-proxy 接入已有反向代理。同时指定 --origin 和 --domain 时，Origin 须为 https://该域名。
后续切换 HTTPS 模式或更换 Cloudflare 密钥：piccovectl https [--cloudflare-token <Token> | --http01]。手动续期：piccovectl cert-renew [--directory 目录]。
--version X.Y.Z 指定发行版本。--package（或 --archive）接受本地发行包或 HTTPS .tar.gz 地址，同目录需要 SHA256SUMS。
--data-dir <宿主机目录> 将图片与媒体存入独立目录；已安装实例可用 piccovectl config --data-dir 在线切换。
--restore <备份包.tar或目录> 在新机器从原路径安装并恢复，可搭配 --data-dir、--install-docker 与 --non-interactive。
也可显式传入 install、update、upgrade、uninstall、status、https、config、doctor 或 user 等子命令。
HELP
        exit 0 ;;
    ''|-*) set -- setup "$@" ;;
esac
[ "$(uname -s)" = Linux ] || die '仅支持 Linux x86_64 / aarch64'
case $(uname -m) in
    x86_64) arch=x86_64 ;;
    arm64|aarch64) arch=aarch64 ;;
    *) die '仅支持 Linux x86_64 / aarch64' ;;
esac

# With piped input, $0 is the interpreter. Only an actual script path identifies a bundled CLI.
local_ctl=
case $0 in
    */*|*.sh)
        case ${0##*/} in sh|dash|bash|ash) ;; *)
            script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
            for ctl in "$script_dir/bin/piccovectl" "$script_dir/../bin/piccovectl"; do
                if [ -x "$ctl" ]; then local_ctl=$ctl; break; fi
            done ;;
        esac ;;
esac
directory_set=false
package=
version=
action=$1
restoring=false
# Rotate the original argv once. Consume only our source selectors and keep other values verbatim.
remaining=$#
literal=false
while [ "$remaining" -gt 0 ]; do
    arg=$1; shift; remaining=$((remaining - 1))
    if [ "$literal" = true ]; then set -- "$@" "$arg"; continue; fi
    case $action:$arg in
        *:--) literal=true; set -- "$@" "$arg" ;;
        *:--directory|*:--install-dir) directory_set=true; set -- "$@" "$arg" ;;
        setup:--restore|install:--restore|restore:--backup)
            restoring=true; set -- "$@" "$arg" ;;
        *:--package|*:--archive|setup:--version|install:--version|update:--version|upgrade:--version)
            [ "$remaining" -gt 0 ] && [ -n "$1" ] || die "$arg 缺少参数"
            case $1 in --*) die "$arg 缺少参数" ;; esac
            case $arg in
                --version)
                    [ -z "$version" ] || die '重复指定版本'
                    version=$1
                    if [ -n "$local_ctl" ]; then set -- "$@" "$arg" "$1"; fi ;;
                *) [ -z "$package" ] || die '--package / --archive 不可重复'; package=$1 ;;
            esac
            shift; remaining=$((remaining - 1)) ;;
        *) set -- "$@" "$arg" ;;
    esac
done
valid_version() {
    case $1 in ''|*[!0-9.]*) return 1 ;; esac
    printf '%s\n' "$1" | LC_ALL=C grep -Eq '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$'
}
if [ -n "$version" ]; then
    valid_version "$version" || die '版本必须为 X.Y.Z'
    [ -z "$package" ] || die '不能同时指定发行包与版本'
fi

work=
child=
cleanup() {
    if [ -n "$child" ]; then
        kill -TERM "$child" 2>/dev/null || :
        wait "$child" 2>/dev/null || :
    fi
    if [ -n "$work" ]; then rm -rf -- "$work"; fi
}
trap cleanup 0
trap 'exit 130' INT
trap 'exit 143' TERM
launch() {
    # Data staging uses the selected disk or the CLI's disk-backed default.
    if [ "$restoring" = true ]; then unset TMPDIR; fi
    if [ ! -t 0 ] && [ -r /dev/tty ] && { true </dev/tty; } 2>/dev/null; then
        "$@" </dev/tty &
    else
        exec 3<&0
        "$@" <&3 3<&- &
        exec 3<&-
    fi
    child=$!
    code=0
    wait "$child" || code=$?
    child=
    exit "$code"
}
if [ -n "$local_ctl" ] && [ -z "$package" ]; then
    launch "$local_ctl" "$@"
fi
# A downloaded CLI runs outside the caller's installation and cannot infer its custom directory.
if [ -n "$local_ctl" ] && [ "$directory_set" = false ]; then
    instance=$(CDPATH= cd -- "$(dirname -- "$local_ctl")/.." && pwd)
    if [ -f "$instance/.piccove-install-pending.json" ] || { [ -f "$instance/.env" ] && [ -f "$instance/compose.yml" ] && [ -f "$instance/release.json" ]; }; then
        set -- "$@" --directory "$instance"
    fi
fi

command -v tar >/dev/null || die '请先安装 tar'
if command -v sha256sum >/dev/null; then
    checksum() { sha256sum < "$1"; }
elif command -v shasum >/dev/null; then
    checksum() { shasum -a 256 < "$1"; }
else die '请先安装 sha256sum 或 shasum'; fi
archive_name() { printf 'piccove-v%s-linux-%s.tar.gz' "$1" "$arch"; }
fetch() { curl --proto '=https' --proto-redir '=https' -fsSL "$@"; }
repo=https://github.com/dovetaill/PicCove
url=
case $package in
    ''|https://*)
        command -v curl >/dev/null || die '联网下载需要 curl 和 CA 证书'
        if [ -n "$package" ]; then
            url=$package
            path=${url%%[?#]*}
            archive=${path##*/}
            base=${path%/*}
        else
            if [ -z "$version" ]; then
                latest=$(fetch --max-time 30 -o /dev/null -w '%{url_effective}' "$repo/releases/latest") || die '读取最新稳定版失败'
                tag=${latest##*/}
                version=${tag#v}
                [ "$tag" = "v$version" ] && valid_version "$version" || die '最新稳定版 tag 无效'
            fi
            archive=$(archive_name "$version")
            base=$repo/releases/download/v$version
            url=$base/$archive
        fi ;;
    *://*) die '发行包下载地址必须使用 HTTPS' ;;
    *)
        [ -f "$package" ] || die '本地发行包不存在'
        parent=$(CDPATH= cd -- "$(dirname -- "$package")" && pwd)
        archive=${package##*/}
        [ -f "$parent/SHA256SUMS" ] || die '发行包同目录缺少 SHA256SUMS' ;;
esac
stem=${archive%.tar.gz}
release=${stem#piccove-v}
release=${release%-linux-"$arch"}
valid_version "$release" && [ "$archive" = "$(archive_name "$release")" ] || die "发行包须为当前架构的 piccove-vX.Y.Z-linux-$arch.tar.gz"

space() {
    LC_ALL=C df -Pk "$1" | awk 'END {if ($4 !~ /^[0-9]+$/) exit 1; print $4}'
}
primary=${TMPDIR:-/tmp}
fallback=${PICCOVE_BOOTSTRAP_FALLBACK:-/var/tmp}
for location in "$primary" "$fallback"; do
    if [ -n "$work" ]; then rm -rf -- "$work"; work=; fi
    [ -d "$location" ] && [ -w "$location" ] || continue
    available=$(space "$location") || continue
    [ "$available" -gt 1024 ] || continue
    limit=$(((available - 1024) * 1024))
    if [ -z "$url" ]; then
        bytes=$(wc -c < "$package")
        [ "$bytes" -le "$limit" ] || continue
    fi
    work=$(mktemp -d "$location/piccove-bootstrap.XXXXXXXX") || continue
    if [ -n "$url" ]; then
        fetch --max-time 30 --max-filesize 65536 -o "$work/SHA256SUMS" "$base/SHA256SUMS" || die '下载 SHA256SUMS 失败'
        if fetch --max-time 300 --max-filesize "$limit" -o "$work/$archive" "$url"; then :
        else
            code=$?
            case $code in 23|63) continue ;; *) die "下载发行包失败（curl $code）" ;; esac
        fi
    else
        cp -- "$parent/SHA256SUMS" "$work/SHA256SUMS"
        cp -- "$package" "$work/$archive"
    fi
    expected=$(LC_ALL=C awk -v name="$archive" '
        $2 == name || $2 == "*"name { if(NF!=2 || length($1)!=64 || $1~/[^[:xdigit:]]/) exit 1; print tolower($1); n++ }
        END { if(n!=1) exit 1 }' "$work/SHA256SUMS") || die '发行包 SHA256SUMS 条目无效或重复'
    actual=$(checksum "$work/$archive")
    [ "${actual%% *}" = "$expected" ] || die '发行包 SHA-256 校验失败'
    # The Rust unpacker caps a release at 2 GiB. The gzip trailer gives its tar size in bytes.
    expanded=$(tail -c 4 "$work/$archive" | od -An -tu1 | awk 'NF==4 {printf "%.0f", $1+256*$2+65536*$3+16777216*$4}')
    [ -n "$expanded" ] || die '发行包 gzip 长度无效'
    available=$(space "$location") || continue
    [ "$available" -gt $(((expanded + 1023) / 1024 + 1024)) ] || continue
    tar -xOzf "$work/$archive" "$stem/bin/piccovectl" > "$work/piccovectl" || die '从发行包提取 piccovectl 失败'
    [ -s "$work/piccovectl" ] || die '发行包中的 piccovectl 为空'
    available=$(space "$location") || continue
    [ "$available" -gt $(((expanded + 1023) / 1024 + 1024)) ] || continue
    chmod 0700 "$work/piccovectl"
    if [ "$location" != "$primary" ]; then echo "临时目录空间不足或不可用，已改用 $location" >&2; fi
    TMPDIR=$work; export TMPDIR
    case $action in setup|install|update|upgrade) set -- "$@" --archive "$work/$archive" ;; esac
    launch "$work/piccovectl" "$@"
done
die "安装临时空间不足或不可用（已检查 $primary、$fallback）"
