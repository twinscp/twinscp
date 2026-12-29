# TwinSCP на Rust и Qt Quick

## Что перенесено

| Сценарий | Rust и QML | Текущий клиент Python |
| --- | --- | --- |
| Менеджер сессий → Импорт из WinSCP.ini… | Окно замены префикса, чтение INI, кодировки, преобразование путей, выбор протокола и порта | Выбор файла, уникальные имена и идентификаторы, обновление дерева, сохранение сессий и итоговое сообщение |
| Удалённая панель → F9 или «Свойства / Права (Chmod)» | Окно режима, флажки rwx, восьмеричная и символьная запись, особые биты | Чтение и применение прав на сервере, обработка ошибок, обновление строки |

Остальные окна, вкладки, протоколы, редактор и автозагрузка продолжают работать через Python.
Оба режима используют одни и те же настройки, системное хранилище и профили.
Подтверждённый импорт сохраняет сессии, а «Применить» меняет права на сервере.
Для возврата к исходному интерфейсу достаточно запустить `main.py` напрямую.

## Сборка

Сначала подготовьте `.venv` по [инструкции клиента](../README.md#запуск).
Все команды запускайте из корня проекта.

### Windows x64

Для MinGW нужны [rustup](https://rustup.rs/), Rust stable GNU, Qt 6.8.3 и компилятор MinGW 13.1 из того же комплекта. На этой машине SDK уже установлен в `C:\Tools\TwinSCP`. Запуск из PowerShell выполняет сборку и открывает клиент.

```powershell
.\scripts\rust.ps1
```

На другой машине можно установить компоненты в каталог с коротким путём без пробелов и кириллицы. Переменная `TWINSCP_TOOLS` задаёт корень комплекта для скрипта.

```powershell
rustup toolchain install stable-x86_64-pc-windows-gnu --profile minimal --component clippy,rustfmt
$env:TWINSCP_TOOLS = 'C:\Tools\TwinSCP'
.\.venv\Scripts\python.exe -m venv "$env:TWINSCP_TOOLS\aqt"
$python = "$env:TWINSCP_TOOLS\aqt\Scripts\python.exe"
& $python -m pip install aqtinstall
& $python -m aqt install-qt windows desktop 6.8.3 win64_mingw -O "$env:TWINSCP_TOOLS\Qt"
& $python -m aqt install-tool windows desktop tools_mingw1310 qt.tools.win64_mingw1310 -O "$env:TWINSCP_TOOLS\Qt"
```

Скрипт на время сборки настраивает `QMAKE`, пути поиска DLL и штатные библиотеки компоновки Rust GNU.
Если в пути к Rust есть пробелы или кириллица, он создаёт в каталоге комплекта ссылки NTFS на пользовательские `.cargo` и `.rustup`. Выберите каталог, доступный для записи только доверенным пользователям.

### Linux и macOS

Установите стабильный Rust, компилятор C++17 и совместимый Qt 6 с модулями Qt Core, Gui, Network, Qml, Quick, Quick Controls, Layouts и инструментами разработки QML. При необходимости задайте `QMAKE` полным путём к qmake из комплекта Qt 6. Для запуска используйте `cargo run --locked -p twinscp`. Эти платформы пока не проверялись.

## Проверки

```powershell
.\scripts\rust.ps1 check --workspace --locked
.\scripts\rust.ps1 clippy --workspace --all-targets --locked '--' -D warnings
.\scripts\rust.ps1 test --workspace --locked
.\.venv\Scripts\python.exe -m unittest discover -s tests
```

Для тестов Python требуются зависимости из `requirements-dev.txt`. Для теста QML без дисплея задайте `QT_QPA_PLATFORM=offscreen` и `QT_QUICK_BACKEND=software`. Чистое ядро проверяется отдельно через `cargo test -p twinscp-core`, для него Qt не нужен.

## Граница между частями приложения

- `rust/core` содержит правила импорта и представления прав. Библиотека не зависит от Qt.
- `rust/desktop` собирает окна QML в ресурсы и регистрирует `DialogModel` через CXX-Qt. Состояние QObject меняется в потоке Qt.
- На время перехода `twinscp` запускает клиент из `.venv` и передаёт ему путь к собственному исполняемому файлу. Для каждого нового окна `ui/native_dialogs.py` асинхронно запускает отдельный процесс `twinscp --dialog`. Это разделяет библиотеки Qt у PySide6 и MinGW.
- Запрос и ответ передаются через стандартные потоки в JSON. В запросе только вид окна, путь и, для F9, текущий режим. Пустой ответ `null` означает отмену. В импорт попадают только разрешённые поля профиля. Пароли, содержимое ключей и идентификаторы из INI не передаются. Чтение INI начинается после закрытия окна QML. При ошибке дочернего процесса клиент не применяет изменения.
