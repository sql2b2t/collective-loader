#!/bin/sh
set -eu
CDPATH= cd -- "$(dirname -- "$0")" || exit 1

if [ -x ./collective-launcher ]; then
  exec ./collective-launcher "$@"
fi
if [ -x ./target/release/collective-launcher ]; then
  exec ./target/release/collective-launcher "$@"
fi

printf 'Бинарник collective-launcher не найден. Собери проект командой: cargo build --release\n' >&2
exit 1
