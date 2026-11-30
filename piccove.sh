#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
case ${1:-} in
    build|version|release|validate)
        if [ ! -f "$root/scripts/release.py" ]; then
            echo '打包与发版命令请在源码仓库中运行' >&2
            exit 1
        fi
        exec python3 -B "$root/scripts/release.py" "$@" ;;
esac
if [ -x "$root/bin/piccovectl" ]; then
    exec "$root/bin/piccovectl" --directory "$root" "$@"
fi
if command -v piccovectl >/dev/null 2>&1; then
    exec piccovectl "$@"
fi
echo '请先按 docs/OPERATIONS.md 安装 GitHub Release 中的 piccovectl。' >&2
exit 1
