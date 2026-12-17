#!/bin/sh
set -eu
CDPATH= cd -- "$(dirname -- "$0")" || exit 1

if [ -x ./target/release/collective-loader ]; then
  exec ./target/release/collective-loader "$@"
fi

if [ -x ./collective-loader ]; then
  exec ./collective-loader "$@"
fi
printf 'Бинарник collective-loader не найден. Собери проект командой: cargo build --release\n' >&2
exit 1
