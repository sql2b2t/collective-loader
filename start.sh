#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "$0")"
JAVA=java
if [[ -n "${JAVA_HOME:-}" && -x "$JAVA_HOME/bin/java" ]]; then JAVA="$JAVA_HOME/bin/java"; fi
os=$(uname -s)
arch=$("$JAVA" -XshowSettings:properties -version 2>&1 | awk '/^[[:space:]]*os.arch = / {print $3; exit}')
case "$os:$arch" in
  Linux:amd64|Linux:x86_64) fx=linux ;;
  Linux:aarch64|Linux:arm64) fx=linux-aarch64 ;;
  Darwin:aarch64|Darwin:arm64) fx=mac-aarch64 ;;
  Darwin:x86_64|Darwin:amd64) fx=mac ;;
  *) printf 'Неподдерживаемая платформа Java: %s / %s\n' "$os" "$arch" >&2; exit 1 ;;
esac
exec "$JAVA" -cp "launcher.jar:lib/gson-2.13.1.jar:lib/imageio/*:lib/javafx/$fx/*" MainKt "$@"
