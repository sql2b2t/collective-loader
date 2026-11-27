#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "$0")"
cp_compile=$(printf '%s:' lib/javafx/linux/*.jar)
kotlinc src/*.kt -cp "${cp_compile}lib/gson-2.13.1.jar" -include-runtime -d launcher.new.jar
java -cp 'launcher.new.jar:lib/gson-2.13.1.jar:lib/javafx/linux/*' MainKt --self-test
mv launcher.new.jar launcher.jar
