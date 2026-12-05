#!/usr/bin/env bash
set -Eeuo pipefail
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
[[ $(id -u) != 0 ]] || { echo '请使用普通开发账号构建。' >&2; exit 1; }

mode="debug"
tag=""
output_arg=""
while [[ $# -gt 0 ]]; do
    case "$1" in
        --release)
            mode="release"
            shift
            ;;
        --tag)
            [[ $# -ge 2 ]] || { echo '缺少 --tag 参数值。' >&2; exit 1; }
            tag="$2"
            shift 2
            ;;
        -*)
            echo "未知参数：$1" >&2
            exit 1
            ;;
        *)
            [[ -z "$output_arg" ]] || { echo '用法：bash scripts/build-android.sh [--release --tag vX.Y.Z] <新的 APK 输出目录>' >&2; exit 1; }
            output_arg="$1"
            shift
            ;;
    esac
done

[[ -n "$output_arg" ]] || { echo '用法：bash scripts/build-android.sh [--release --tag vX.Y.Z] <新的 APK 输出目录>' >&2; exit 1; }
if [[ "$mode" == "release" ]]; then
    [[ "$tag" =~ ^v([0-9]+)\.([0-9]+)\.([0-9]+)$ ]] || { echo '正式构建必须提供形如 v1.0.0 的 --tag。' >&2; exit 1; }
    ver_major="${BASH_REMATCH[1]}"
    ver_minor="${BASH_REMATCH[2]}"
    ver_patch="${BASH_REMATCH[3]}"
    export PICCOVE_VERSION_NAME="${ver_major}.${ver_minor}.${ver_patch}"
    computed_code=$(( 10#${ver_major} * 10000 + 10#${ver_minor} * 100 + 10#${ver_patch} ))
    if (( computed_code < 10 )); then
        computed_code=10
    fi
    export PICCOVE_VERSION_CODE="$computed_code"
fi

[[ -d ${ANDROID_HOME:-}/platforms/android-36 && ( -d ${ANDROID_HOME:-}/build-tools/35.0.0 || -d ${ANDROID_HOME:-}/build-tools/36.0.0 ) ]] || { echo '需要 ANDROID_HOME 指向已安装 Android 36 平台和 Build Tools 35.0.0/36.0.0 的 SDK。' >&2; exit 1; }
output=$(realpath -m -- "$output_arg")
[[ ! -e "$output" ]] || { echo '输出目录已存在，拒绝覆盖。' >&2; exit 1; }
work=$(mktemp -d /var/tmp/piccove-android-build-XXXXXX)
build_pid=''
cleanup() {
    if [[ -n "$build_pid" ]]; then
        kill -TERM -- "-$build_pid" 2>/dev/null || true
        wait "$build_pid" 2>/dev/null || true
    fi
    rm -rf -- "$work"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
mkdir -p "$work/source" "$work/tmp" "$work/android-user"
tar -C "$root/apps/android" --exclude='./.gradle' --exclude='./build' --exclude='./app/build' --exclude='./local.properties' -cf - . | tar -C "$work/source" -xf -

if [[ -n "${ANDROID_KEYSTORE_BASE64:-}" ]]; then
    umask 077
    printf '%s' "$ANDROID_KEYSTORE_BASE64" | base64 -d > "$work/release-signing.jks"
    export ANDROID_KEYSTORE_PATH="$work/release-signing.jks"
fi

export GRADLE_USER_HOME=$work/gradle ANDROID_USER_HOME=$work/android-user TMPDIR=$work/tmp
export JAVA_TOOL_OPTIONS="${JAVA_TOOL_OPTIONS:-} -Duser.home=$work/android-user -Djava.io.tmpdir=$work/tmp"
cd "$work/source"

if [[ "$mode" == "release" ]]; then
    setsid bash gradlew --no-daemon -Djava.io.tmpdir="$work/tmp" testDebugUnitTest lintDebug assembleRelease &
    apk_src="app/build/outputs/apk/release/app-release.apk"
    apk_name="piccove-android-v${PICCOVE_VERSION_NAME}.apk"
else
    setsid bash gradlew --no-daemon -Djava.io.tmpdir="$work/tmp" testDebugUnitTest lintDebug assembleDebug &
    apk_src="app/build/outputs/apk/debug/app-debug.apk"
    apk_name="piccove-android-debug.apk"
fi

build_pid=$!
printf '构建工作目录：%s；进程组：%s\n' "$work" "$build_pid"
wait "$build_pid"
build_pid=''
mkdir -p "$output"
cp "$apk_src" "$output/$apk_name"
(cd "$output" && sha256sum "$apk_name" > SHA256SUMS)
echo "APK：$output/$apk_name"
