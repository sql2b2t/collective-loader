# Collective Loader

Лаунчер Collective Client для Minecraft 1.21.4, 1.21.11 и 26.2 на Rust (`egui`).

Устанавливает Minecraft, Fabric, встроенный клиент, Fabric API и Baritone. Внутри: автозагрузка Adoptium Java при отсутствии подходящей, выделение ОЗУ (`-Xmx`), каталог Modrinth и управление установленными модами, 15 тем + настройка цветов в «Своей теме», анимации и фоновый GLSL-шейдер.

Вход через Microsoft временно отключён — используется локальный режим.

## Запуск

Java для окна лаунчера не требуется.
- Linux: `./start.sh` или `./collective-launcher`
- Windows: `start.bat` или `collective-launcher.exe`
- macOS: `./start.command` (сборки macOS не подписаны)

Папка `client-jars/` должна лежать рядом с бинарником.

## Сборка из исходников

Требуется Rust (`cargo`).
- Linux / macOS: `./build.sh`
- Windows: `build.bat`

Релизные архивы, `.deb` и `.rpm` собираются через GitHub Actions по тегу `v*`.
Исходники старой Kotlin-версии сохранены в `src/`.
