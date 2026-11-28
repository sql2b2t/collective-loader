#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "$0")"

if [[ -x ./collective-launcher ]]; then
  exec ./collective-launcher "$@"
fi
if [[ -x ./target/release/collective-launcher ]]; then
  exec ./target/release/collective-launcher "$@"
fi

printf 'Бинарник collective-launcher не найден. Запусти ./build.sh для сборки.\n' >&2
exit 1
