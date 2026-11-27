# Collective Loader

Лаунчер Collective Client для Minecraft 1.21.4, 1.21.11 и 26.2.

Устанавливает Minecraft, Fabric, Fabric API и Baritone. Внутри есть каталог Modrinth, выбор Java, 15 тем и настройка цветов.

## Запуск

Нужна Java 21 или новее. Windows: `start.bat`. Linux: `./start.sh`. macOS: `start.command`.

Microsoft-вход требует собственного Application Client ID с включённым public client flow. Сессия хранится в памяти до закрытия приложения.

## Сборка

Нужен Kotlin CLI. Linux: `./build.sh`. Windows: `build.bat`.

Релизные архивы собираются GitHub Actions по тегу `v*`. Сборки macOS не подписаны.
