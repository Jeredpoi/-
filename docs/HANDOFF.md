# Isle — передача дел

Isle — «динамический остров» (чёлка) для Windows на WPF / .NET 8. Он живёт сверху по центру экрана, по клику раскрывается в панель с вкладками.

## Сборка и выпуск

- Локально (Linux-контейнер, только компиляция, без запуска):
  ```bash
  export DOTNET_ROOT=<папка dotnet>
  export PATH=$DOTNET_ROOT:$PATH DOTNET_CLI_TELEMETRY_OPTOUT=1
  dotnet build src/Isle/Isle.csproj -c Release -p:EnableWindowsTargeting=true -nologo -v q
  ```
  Две `export` — отдельными командами. Если dotnet нет, поставь .NET 8 SDK через `dotnet-install.sh` в scratchpad.
- CI: `.github/workflows/build.yml`.
  - Что делает: тесты (`tests/Isle.Tests`), self-contained publish, установщик Inno Setup (`installer/Isle.iss`).
  - Выпуск: на каждый push в `main` — GitHub Release `v0.2.<run>`. Приложение обновляется само (`Services/UpdateService.cs`).
- `bench.yml` — стенд плавности снимков (`Isle.exe --bench`), запускается вручную или пушем в ветку `isle-bench*`.
- GitHub — только REST через `gh api`, porcelain-команды вроде `gh pr` не работают:
  - создать PR: `gh api repos/Jeredpoi/-/pulls -X POST -f title=... -f head=<ветка> -f base=main -F body=@file -F draft=true`;
  - перевести из черновика: `gh api -X POST repos/Jeredpoi/-/pulls/N/ccr/ready_for_review`;
  - влить: `gh api -X PUT repos/Jeredpoi/-/pulls/N/merge -f merge_method=squash -f sha=<head sha>`;
  - CI коммита: `gh api repos/Jeredpoi/-/commits/<sha>/check-runs`.

## Где что лежит (`src/Isle`)

| Путь | Что там |
|---|---|
| `App.xaml.cs` | Старт, единственный экземпляр (mutex), `RestartSelf()` |
| `AppHost.cs` | Глобальные сервисы: `AppHost.Media`, `AppHost.Clipboard`, `AppHost.Window` |
| `MainWindow.xaml(.cs)` | Сам остров: свёрнутое и раскрытое состояние, пружины размера, всплывашки (`ToastBus`), таймер в чёлке, подкраска цветом обложки, клики по уведомлениям |
| `MainWindow.Fit.cs` | Размер окна. Ширина всегда `FullW·scale`, меняется **только высота** (иначе остров прыгал влево-вправо) |
| `MainWindow.Gpu.cs` | Эксперимент с DWM-композицией. **Принудительно выключен**: в WPF даёт белое мерцание, серые квадраты, мёртвую зону для кликов |
| `Tools.cs` | Снимки экрана: `Done()` — в буфер, PNG, тост; `MarkEarlyCopied` |
| `Overlays/CaptureOverlay*.cs` | Слой выделения области, пометки, мозаика. `SaveMarkup()` кладёт картинку в буфер **до** полёта в чёлку |
| `Overlays/ShotFlight.cs` | Анимация полёта снимка в чёлку |
| `Overlays/ImageEditor.cs` | Редактор картинки из всплывашки |
| `Views/*View.xaml` | Вкладки: Home (плеер, текст песни, инструменты), Clipboard, Shelf, Phone, Text, Chat, Notes, Weather, Controls, Calendar |
| `Views/SettingsWindow.xaml(.cs)` | Настройки. `RestartRow` — кнопка «Перезапустить» (сейчас скрыта) |
| `Services/MediaService.cs` | Плеер через системные медиа-сессии Windows (SMTC): источники, повтор (выкл → плейлист → трек), перемешивание |
| `Services/SpotifyAuth.cs`, `SpotifyControl.cs` | Привязка Spotify (PKCE) и Web API: повтор, перемешивание, громкость, очередь `QueueAsync`/`SkipToAsync`. Управление требует Premium; без него всё идёт через Windows |
| `Services/NotificationService.cs`, `NotificationApps.cs` | Уведомления приложений: охват, имена и цвета приложений, действия по клику (код, ссылка, загрузки) |
| `Services/ClipboardService.cs`, `ClipboardWrite.cs` | История буфера. Запись идёт через OLE с коротким ожиданием; новая запись отменяет отложенную |
| `Services/ScreenTools.cs` | Захват экрана, `NewShotPath`, `CopyImage` |
| `Services/Storage.cs` | Настройки `AppSettings` в `%AppData%\Isle` |
| `Services/Journal.cs` | Журнал. `Journal.Debug` — диагностика, пишется при `Verbose` |
| `Helpers/FrameClock.cs` | Общий тик кадров, `MarkActive()`, адаптивная частота `Due()` |
| `Helpers/Spring.cs`, `LiquidEdge.cs` | Пружины (полу-неявный Эйлер, шаг ≤ 1/240 с) и «жидкий» край |
| `Helpers/IslandFx.cs` | Гирлянда (спрайты 5 цветов × 12 яркостей), эффекты острова |
| `Helpers/SnowFall*.cs`, `FallingSnowOverlay.cs` | Снег с глубиной и ветром, бульдозер; полноэкранный снег рисуется через GPU (`GpuWindow`) |
| `Helpers/FileBadge.cs` | Векторные плашки типов файлов (JS, PDF…) |
| `Themes/Styles.xaml` | Стили: `Ghost`, `Bare`, `CardBox`, ресурсы `ChipBg`, `Muted`, `Accent`… |

## Как это работает (важное)

- **Прозрачность WPF.** Окно layered (`AllowsTransparency`): каждый кадр копируется с GPU целиком, цена пропорциональна площади окна. Поэтому окно держим минимальным по высоте, а анимации — с адаптивной частотой кадров. Пробовали DWM-путь, он в WPF не работает. Переход на WinUI, Avalonia или WebView2 пользователь отверг: WebView2 съест много памяти.
- **Spotify.**
  - Порядок очереди API менять не даёт: переставлять и удалять нельзя.
  - Умное перемешивание через API не включается.
  - Переход к треку очереди сделан как «дальше» N раз.
- **Снимки.** Буфер обновляется сразу по «Сохранить». Был баг: пока шёл полёт в чёлку, вставлялся старый скриншот.

## История последней сессии (PR #185–#201, всё влито)

- Снег через GPU, снег с глубиной и ветром, гирлянда спрайтами, пружины, значки типов файлов.
- GPU-композиция острова выключена и скрыта; окно меняет только высоту (#194).
- Плавная подкраска обложкой и углы гирлянды (#195).
- Очередь Spotify в меню кнопки источника с обложками и переключением; полупрозрачная кнопка источника; повтор по кругу (#196, #197).
- Уведомления: шире охват, разные действия по клику, средний клик скрывает (#198).
- Таймер без значка в кольце (#199).
- Снимок попадает в буфер сразу (#200); README обновлён (#201).

## Открытые хвосты и идеи

- Проверить на Windows:
  - клики по уведомлениям — код, ссылка, «загрузка завершена»;
  - очередь Spotify — обложки, переключение;
  - быструю вставку скриншота.
- Уведомления, пропущено:
  - свайп для скрытия;
  - кнопки действий из тоста;
  - аватар отправителя;
  - «5 мин назад».
- Очередь Spotify, по желанию пользователя:
  - «Сыграть следующим»;
  - своя плавная панель вместо стандартного меню.
- Не делать без просьбы: пропуск кликов сквозь область вокруг пилюли; переписывание отрисовки на DirectComposition.
