#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
case ${1:-} in
    version|validate|build|release|assemble|publish-ci|smoke|test-cli|test-http|api-smoke)
        if [ ! -f "$root/apps/api/Cargo.toml" ]; then
            echo '打包与发版命令请在源码仓库中运行' >&2
            exit 1
        fi
        command -v cargo >/dev/null || { echo '源码工程工具需要 cargo' >&2; exit 1; }
        export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/apps/api/target}"
        exec cargo run --locked --manifest-path "$root/apps/api/Cargo.toml" --bin xtask -- "$@" ;;
esac
if [ -x "$root/bin/piccovectl" ]; then
    exec "$root/bin/piccovectl" --directory "$root" "$@"
fi
if command -v piccovectl >/dev/null 2>&1; then
    exec piccovectl "$@"
fi
echo '请先按 docs/OPERATIONS.md 安装 GitHub Release 中的 piccovectl。' >&2
exit 1
