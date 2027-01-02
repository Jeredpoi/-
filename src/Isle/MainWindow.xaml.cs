using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Threading;
using Isle.Native;
using Isle.Services;

namespace Isle
{
    public enum IslandState { Collapsed, Toast, Expanded }

    public partial class MainWindow : Window
    {
        private const int HkToggle = 1, HkCommand = 2, HkClipboard = 3, HkShot = 4, HkVoice = 5, HkVoiceCmd = 6, HkPrint = 7, HkRecord = 8, HkBar = 9, HkPlow = 10;
        private static readonly Size ExpandedSize = new(900, 470);

        private HwndSource _src;
        private IntPtr _hwnd;
        private readonly List<int> _registeredHotkeys = new();
        private readonly Dictionary<string, FrameworkElement> _views = new();
        private readonly Queue<Toast> _toasts = new();
        private Helpers.Character[] _characters;
        private Toast _currentToast;
        private readonly DispatcherTimer _toastTimer = new();
        private readonly DispatcherTimer _clock = new() { Interval = TimeSpan.FromSeconds(1) };
        private readonly DispatcherTimer _leaveClose = new() { Interval = TimeSpan.FromMilliseconds(550) };
        private readonly DispatcherTimer _oledHide = new();
        private readonly DispatcherTimer _weatherTimer = new() { Interval = TimeSpan.FromMinutes(20) };
        // Повтор после неудачной загрузки (нарастающая пауза) и «склейка» всплеска сетевых событий в один запрос
        private readonly DispatcherTimer _weatherRetry = new();
        private readonly DispatcherTimer _weatherNetDebounce = new() { Interval = TimeSpan.FromSeconds(4) };
        private readonly System.Threading.SemaphoreSlim _weatherGate = new(1, 1);
        private static readonly int[] WeatherRetrySeconds = { 15, 30, 60, 120, 300 };
        private int _weatherFailures;
        private System.Net.NetworkInformation.NetworkAddressChangedEventHandler _weatherAddrHandler;
        private System.Net.NetworkInformation.NetworkAvailabilityChangedEventHandler _weatherAvailHandler;
        private Microsoft.Win32.PowerModeChangedEventHandler _weatherPowerHandler;
        private readonly DispatcherTimer _steamTimer = new() { Interval = TimeSpan.FromSeconds(8) };
        private readonly DispatcherTimer _downloadKick = new() { Interval = TimeSpan.FromMilliseconds(300) };
        private bool _downloadPollInProgress;
        private readonly Random _rnd = new();
        private DateTime _nextBlink = DateTime.Now.AddSeconds(3);
        private bool _oledHidden;
        private bool _fullscreenHidden;
        private bool _fullscreenPeek;
        private readonly DispatcherTimer _peekTimer = new();
        private readonly DispatcherTimer _topmost = new() { Interval = TimeSpan.FromSeconds(2) };
        private bool _pinned;
        private bool _collapseAfterCaptureRestore;
        private readonly DispatcherTimer _captureRestore = new() { Interval = TimeSpan.FromMilliseconds(720) };
        private string _currentTab = "home";
        /// <summary>Какая вкладка панели выбрана (id: home, clip, …) — знакомство по ней понимает, что открыт буфер.</summary>
        public string CurrentTab => _currentTab;
        /// <summary>Вкладки нельзя строить, пока не созданы сервисы (RadioButton шлёт Checked прямо из InitializeComponent).</summary>
        private bool _ready;

        private IslandState _state = IslandState.Collapsed;
        public IslandState State
        {
            get => _state;
            private set
            {
                if (_state != value) Journal.Info("island", "состояние " + _state + " → " + value);
                _state = value;
                // свёрнутая чёлка целиком кликабельна (раскрывает панель) — рука; у раскрытой и плашек свои курсоры
                if (Island != null && value != IslandState.Toast) Island.Cursor = value == IslandState.Collapsed ? Cursors.Hand : null;
            }
        }
        /// <summary>Окно, которое было активным до того, как пользователь кликнул в остров (туда вставляем из буфера).</summary>
        public IntPtr PreviousForeground { get; private set; }
        private bool _suppressCollapse;
        /// <summary>Не сворачивать остров сам: открыто меню или выпадающий список.</summary>
        public bool SuppressAutoCollapse { get => _suppressCollapse || _openMenus > 0; set => _suppressCollapse = value; }
        /// <summary>Сколько наших меню сейчас открыто — пока они открыты, остров не поднимается поверх них.</summary>
        private static int _openMenus;

        public MainWindow()
        {
            InitializeComponent();
            InitGpuCompose();
            _characters = new[] { Buddy, BuddyMedia, BuddyTimer };
            // пока видна подсказка — не поднимаем остров поверх неё (иначе она «уходит за чёлку»)
            AddHandler(ToolTipService.ToolTipOpeningEvent, new ToolTipEventHandler((_, __) => _tipUntil = DateTime.Now.AddSeconds(8)), true);
            AddHandler(ToolTipService.ToolTipClosingEvent, new ToolTipEventHandler((_, __) => _tipUntil = DateTime.MinValue), true);
            // любое меню приложения: пока открыто — не сворачиваемся и не перекрываем его чёлкой (раньше оно «уходило за окно»)
            // открывшуюся подсказку явно ставим поверх чёлки: окно острова тоже «поверх всех», и без этого подсказка могла оказаться под ним
            EventManager.RegisterClassHandler(typeof(System.Windows.Controls.ToolTip), System.Windows.Controls.ToolTip.OpenedEvent, new RoutedEventHandler((tip, __) =>
            {
                _tipUntil = DateTime.Now.AddSeconds(8);
                void Raise()
                {
                    if (PresentationSource.FromVisual((Visual)tip) is System.Windows.Interop.HwndSource src)
                        SetWindowPos(src.Handle, new IntPtr(-1), 0, 0, 0, 0, 0x0002 | 0x0001 | 0x0010 | 0x0200);
                }
                Raise();
                Dispatcher.InvokeAsync(Raise, DispatcherPriority.ApplicationIdle);
            }));
            EventManager.RegisterClassHandler(typeof(ContextMenu), ContextMenu.OpenedEvent, new RoutedEventHandler((_, __) => _openMenus++));
            EventManager.RegisterClassHandler(typeof(ContextMenu), ContextMenu.ClosedEvent, new RoutedEventHandler((_, __) => _openMenus = Math.Max(0, _openMenus - 1)));
            var s = AppSettings.Current;
            ScaleT.ScaleX = ScaleT.ScaleY = Math.Clamp(s.Scale, 0.7, 2.0);
            DndChip.IsChecked = s.DoNotDisturb; // «Не беспокоить» сохраняется — кнопка должна это показывать после перезапуска

            AppHost.Timer = new TimerService();
            AppHost.Shelf = new ShelfService();
            // проверка путей полки (File.Exists) может висеть на сетевых и ещё не готовых при загрузке дисках — не на UI-потоке
            _ = Task.Run(() =>
            {
                try { var items = AppHost.Shelf.Read(); Dispatcher.InvokeAsync(() => AppHost.Shelf.Fill(items)); }
                catch (Exception ex) { Journal.Warn("shelf", "загрузка: " + ex.Message); }
            });
            AppHost.Clipboard = new ClipboardService();
            AppHost.Reminders = new ReminderService();
            AppHost.Reminders.Start();
            AppHost.Watchers = new SystemWatchers();
            AppHost.Media = new MediaService(Dispatcher);
            AppHost.Audio = new AudioService(Dispatcher);
            AppHost.Notifications = new NotificationService();
            AppHost.Voice = new VoiceService();
            AppHost.Spectrum = new SpectrumService();
            AlarmService.Stopped += () => Dispatcher.InvokeAsync(() =>
            {
                StopAlarmPulse();
                if (_currentToast?.Kind == ToastKind.Alarm) { _toastTimer.Stop(); NextToast(); }
            });
            // живой индикатор громкости голоса в чёлке, пока идёт диктовка
            AppHost.Voice.Level += lvl => Dispatcher.InvokeAsync(() =>
            {
                if (_currentToast?.ReplaceKey != "voice" || !AppHost.Voice.Recording) return;
                VoiceWave.Push(lvl); // столбики волны: чем громче — тем выше
                ToastBuddy.Voice = VoiceWave.Current;
            });
            AppHost.Lyrics = new LyricsState(AppHost.Media);
            _ = AppHost.Lyrics.LoadAsync(AppHost.Media.Current); // трек мог играть ещё до запуска — его смену мы не увидим
            AppHost.Lyrics.Changed += () => { if (State == IslandState.Collapsed) ShowCollapsedContent(true); };
            Edge.Spectrum = ReadSpectrum;
            // гирлянда висит на нижнем крае и гнётся вместе с ним, когда край тянется под музыку
            Fx.EdgeDepth = x => Edge.DepthAt(x);
            Fx.EdgeMoving = () => Edge.Moving && Edge.IsVisible;
            // по Клоди в чёлке можно тыкнуть — курсор-«рука» подсказывает это
            Buddy.Cursor = BuddyMedia.Cursor = BuddyTimer.Cursor = Cursors.Hand;
            // плашка подсвечена (получилось / ошибка / внимание) — край, который тянется к курсору, того же цвета
            Edge.Tint = () => _glowColor is Color g && StatusGlow.Opacity > 0.02 ? (g, StatusGlow.Opacity) : null;
            AppHost.Media.TrackChanged += m => Edge.SpikeColor = DominantColor(m.Cover) ?? AccentColor();
            Edge.Accent = () => _accMixNow > 0.002 ? (_accCur, _accMixNow) : null;
            AiService.BusyChanged += busy => Dispatcher.InvokeAsync(() => { _aiBusy = busy; if (!busy) { Buddy.Cheer(); Edge.DropBead(); } });
            if (!s.ScaleFixV2)
            {
                // прошлая версия сама ставила 130% на 4K — получалось слишком крупно и обрезалось. Возвращаем 100%.
                if (Math.Abs(s.Scale - 1.3) < 0.01) s.Scale = 1.0;
                s.FirstRunDone = true;
                s.ScaleFixV2 = true;
                s.Save();
            }
            ApplyScale();
            if (!s.VoiceDefaultsV2) { s.VoiceAutoPaste = true; s.VoiceDefaultsV2 = true; s.Save(); } // диктовка сразу вставляет текст, где стоит курсор
            // самый первый запуск — приветствие посередине экрана (чуть позже, когда чёлка уже на месте)
            if (AppSettings.IsFreshInstall && !s.WelcomeShown)
            {
                var welcome = new DispatcherTimer { Interval = TimeSpan.FromSeconds(1.2) };
                welcome.Tick += (_, __) => { welcome.Stop(); if (s.WelcomeShown) return; try { Views.WelcomeWindow.ShowOnce(); } catch (Exception ex) { App.Log("welcome: " + ex); } };
                welcome.Start();
            }
            AppHost.Vpn = new VpnService();
            AppHost.Vpn.Changed += () =>
            {
                VpnChip.Visibility = AppHost.Vpn.Active ? Visibility.Visible : Visibility.Collapsed;
                VpnText.Text = string.IsNullOrEmpty(AppHost.Vpn.Country) ? "VPN" : AppHost.Vpn.Country;
                if (VpnCard.Visibility == Visibility.Visible) FillVpnCard();
            };

            ToastBus.Raised += t => Dispatcher.InvokeAsync(() => EnqueueToast(t));
            AppHost.Media.Changed += () => { if (State == IslandState.Collapsed) ShowCollapsedContent(true); UpdateMini(); };
            AppHost.Timer.Changed += () =>
            {
                Clock(); // таймер стартовал или встал — частота часов подстраивается
                UpdateTimerPill();
                if (State == IslandState.Collapsed) ShowCollapsedContent(true);
            };
            AppHost.Timer.Finished += OnTimerFinished;
            AppHost.Audio.VolumeChanged += (v, muted) =>
            {
                if (!AppSettings.Current.VolumeToasts) return;
                int pct = (int)Math.Round(v * 100);
                EnqueueToast(new Toast
                {
                    Kind = ToastKind.Volume, Title = muted ? "Звук выключен" : "Громкость", SpeedText = muted ? "0" : pct.ToString(),
                    Icon = muted ? Icons.Mute : Icons.Volume, On = muted ? false : null,
                    Progress = muted ? 0 : v, ReplaceKey = "volume", Duration = TimeSpan.FromSeconds(1.3)
                });
            };
            AppHost.Watchers.LanguageChanged += () =>
            {
                if (LangChip.Text == AppHost.Watchers.LanguageCode) return;
                LangChip.Text = AppHost.Watchers.LanguageCode;
                AnimateLangChip();
            };
            AppHost.Watchers.FullscreenChanged += fs =>
            {
                _fullscreenHidden = fs && AppSettings.Current.HideInFullscreen;
                ApplyVisibility();
                // Сам по себе полноэкранный режим — не повод уходить на процессор (видео, развёрнутый браузер,
                // мощная видеокарта — на процессоре чёлка на 144 Гц как раз подлагивала). Решает замер раскрытия.
                _slowExpands = 0;
                if (!fs) SetSoftRender(false, "полноэкранное приложение закрыто");
            };
            AppHost.Watchers.GameChanged += game =>
            {
                Helpers.FrameClock.InGame = game;
                RenderForGame(game);
                if (!game) _gameSeen = DateTime.Now; else if (AppHost.Watchers.ShowLoad) AnnounceGame();
                if (State == IslandState.Collapsed) ShowCollapsedContent(false); // часы и погода ↔ нагрузка ПК
            };
            AppHost.WeatherChanged += UpdateWeatherMini;

            _toastTimer.Tick += (_, __) => { _toastTimer.Stop(); NextToast(); };
            _captureRestore.Tick += (_, __) =>
            {
                _captureRestore.Stop();
                // Временное скрытие на время выделения иногда теряет MouseLeave: после снимка
                // проверяем позицию явно, чтобы незакреплённая панель не оставалась раскрытой.
                if (State != IslandState.Expanded || _pinned || SuppressAutoCollapse || !_collapseAfterCaptureRestore) return;
                if (CursorNearIsland(14) || CursorOverOurPopup()) { _captureRestore.Start(); return; }
                Collapse();
            };
            _clock.Tick += (_, __) => Clock();
            _ungrow.Tick += (_, __) =>
            {
                if (CursorNearIsland(10)) return; // ещё рядом — ждём
                _ungrow.Stop();
                _hoverGrown = false;
                if (State == IslandState.Collapsed) ShowCollapsedContent(false);
            };
            _leaveClose.Tick += (_, __) =>
            {
                if (CursorNearIsland(14) || SuppressAutoCollapse || CursorOverOurPopup()) return; // ещё рядом или в нашем меню — ждём
                _leaveClose.Stop();
                if (!IsActive) Collapse();
            };
            _oledHide.Tick += (_, __) => { _oledHide.Stop(); TryOledHide(); };
            _weatherTimer.Tick += async (_, __) => await RefreshWeather();
            _weatherRetry.Tick += async (_, __) => { _weatherRetry.Stop(); await AutoRefreshWeather(); };
            _weatherNetDebounce.Tick += async (_, __) => { _weatherNetDebounce.Stop(); await AutoRefreshWeather(); };
            StartWeatherNetworkWatch();
            _steamTimer.Tick += (_, __) => RefreshSteamDownload();
            // Загрузки по событиям: Steam/браузер записал файл — проверяем через 0,3 с (несколько записей подряд склеиваются).
            // Таймер остаётся подстраховкой: раз в секунду, пока что-то качается (скорость, остаток), и раз в 8 с в простое.
            _downloadKick.Tick += (_, __) => { _downloadKick.Stop(); RefreshSteamDownload(); };
            _dlDoneTimer.Tick += (_, __) => ClearDownloadDone();
            SteamClientApi.Updated += o => Dispatcher.BeginInvoke(new Action(() => OnSteamOverview(o)));
            // не перезапускаем таймер на каждое событие: браузер пишет файл непрерывно, и проверка иначе откладывалась бы бесконечно
            DownloadWatch.Changed += () => Dispatcher.InvokeAsync(() => { if (!_downloadKick.IsEnabled) _downloadKick.Start(); });

            Island.MouseEnter += (_, __) =>
            {
                _leaveClose.Stop();
                _oledHide.Stop();
                _ungrow.Stop();
                // в режиме выреза не тянемся: под чёлкой вкладки браузера, и «вытянутая» чёлка закрывала бы их
                if (State == IslandState.Collapsed && !_hoverGrown && !Helpers.NotchBar.Active) { _hoverGrown = true; AnimateSize(Island.Width + 16, Math.Max(38, Island.Height), 260); } // остров «тянется» к курсору
                // навёл на всплывашку — она не исчезает, пока курсор на ней (и не превращается в панель)
                if (State == IslandState.Toast) { _toastTimer.Stop(); SetToastHover(true); }
                // По наведению на саму чёлку панель НЕ открывается: на ней кнопки (папка загрузки, мини-плеер, таймер),
                // и курсор просто «проходит» по ней. Открывается, когда курсор упирается в верхний край экрана — см. CheckTopPush.
            };
            Island.MouseLeave += (_, __) =>
            {
                // ушёл со всплывашки — она ещё немного побудет и закроется
                SetToastHover(false);
                if (State == IslandState.Toast && _currentToast != null && !AlarmService.Ringing)
                { _toastTimer.Stop(); _toastTimer.Interval = TimeSpan.FromSeconds(2.5); _toastTimer.Start(); }
                if (State == IslandState.Expanded && !_pinned && !IsActive && !SuppressAutoCollapse) _leaveClose.Start();
                // не сжимаемся сразу: курсор на самой границе иначе дёргает остров туда-сюда
                if (State == IslandState.Collapsed && _hoverGrown) { _ungrow.Stop(); _ungrow.Start(); }
                if (State != IslandState.Expanded) ScheduleOledHide(TimeSpan.FromSeconds(1.2));
            };
            Island.PreviewMouseLeftButtonDown += OnIslandMouseDown;
            // средний клик по уведомлению — скрыть его
            Island.PreviewMouseDown += (_, e) =>
            {
                if (e.ChangedButton != MouseButton.Middle || State != IslandState.Toast || _currentToast?.Kind != ToastKind.Notification) return;
                _toastTimer.Stop();
                NextToast();
                e.Handled = true;
            };
            // колёсико над свёрнутой чёлкой — громкость системы, шаг 5 %; плашка громкости (если включена) покажет результат
            Island.MouseWheel += (_, e) =>
            {
                // над уведомлением колесо — к следующему из очереди (пролистать пропущенные)
                if (State == IslandState.Toast && _currentToast?.Kind == ToastKind.Notification && _toasts.Count > 0 && !AlarmService.Ringing)
                {
                    _toastTimer.Stop();
                    NextToast();
                    e.Handled = true;
                    return;
                }
                if (State != IslandState.Collapsed || AppHost.Audio == null) return;
                float v = AppHost.Audio.Volume;
                AppHost.Audio.Volume = Math.Clamp(v + (e.Delta > 0 ? 0.05f : -0.05f), 0f, 1f);
                e.Handled = true;
            };
            Island.MouseRightButtonUp += OnIslandRightClick;
            EdgeStrip.MouseEnter += (_, __) =>
            {
                if (_fullscreenHidden) PeekOverFullscreen();
                else RevealByCursor();
            };
            _peekTimer.Tick += (_, __) =>
            {
                if (Island.IsMouseOver || State == IslandState.Expanded) return; // пока пользуются — не прячем
                if (State == IslandState.Toast && _currentToast != null && PeeksOverFullscreen(_currentToast)) return; // плашка ещё висит
                _peekTimer.Stop();
                _fullscreenPeek = false;
                ApplyVisibility();
            };
            // Другие программы (Fences, виджеты, плееры) тоже ставят себя «поверх всех» — возвращаем остров наверх.
            _topmost.Tick += (_, __) => KeepOnTop();
            Deactivated += (_, __) =>
            {
                MakeNoActivate(true);
                if (State == IslandState.Expanded && !_pinned && !SuppressAutoCollapse && !CursorNearIsland(14) && !CursorOverOurPopup()) Collapse();
            };
            KeyDown += (_, e) =>
            {
                if (e.Key == Key.Escape && AlarmService.Ringing) { AlarmService.Stop(); e.Handled = true; return; }
                if (MatchesCollapseHotkey(e) && State == IslandState.Expanded) { Collapse(); e.Handled = true; return; }
                // Ctrl+1…9 — вкладка по номеру, Ctrl+Tab / Ctrl+Shift+Tab — следующая / предыдущая (только в открытой панели)
                if (State != IslandState.Expanded || Keyboard.Modifiers.HasFlag(ModifierKeys.Alt)) return;
                bool ctrl = Keyboard.Modifiers.HasFlag(ModifierKeys.Control);
                if (!ctrl) return;
                var vis = Helpers.IslandTabs.Visible();
                int n = e.Key >= Key.D1 && e.Key <= Key.D9 ? e.Key - Key.D1 : -1;
                if (n >= 0 && n < vis.Count) { SelectTab(vis[n]); e.Handled = true; }
                else if (e.Key == Key.Tab && vis.Count > 1)
                {
                    int i = vis.IndexOf(_currentTab);
                    int step = Keyboard.Modifiers.HasFlag(ModifierKeys.Shift) ? -1 : 1;
                    SelectTab(vis[((i < 0 ? 0 : i) + step + vis.Count) % vis.Count]);
                    e.Handled = true;
                }
            };
            // таймер в свёрнутой чёлке: правый клик — отменить, средний — пауза/продолжить
            TimerRow.MouseRightButtonUp += (_, e) =>
            {
                CancelIslandTimer();
                e.Handled = true;
            };
            TimerRow.MouseDown += (_, e) =>
            {
                if (e.ChangedButton != MouseButton.Middle) return;
                var timer = AppHost.Timer;
                if (timer == null) return;
                if (timer.Running) timer.Pause(); else timer.Start();
                e.Handled = true;
            };
            Snow.Source = Island;
            StartSnowSeasonWatch();
            Fx.Attach(Island);
            TimerRow.Background = Brushes.Transparent; // чтобы клик ловился по всей строке
            TimerRow.ToolTip = "Клик — открыть · кнопка × — отменить · средняя кнопка мыши — пауза";

            Island.SizeChanged += (_, __) =>
            {
                UpdateClip();
                Edge.Margin = new Thickness(24, Math.Max(0, Island.ActualHeight - 1), 24, 0);
                Edge.CornerRadius = Island.CornerRadius.BottomLeft;
            };
            // Подсказку «положу на полку» показываем только у свёрнутой чёлки: в открытой файл можно бросить на нужное место (ярлыки, полка)
            Island.DragEnter += (_, e) => { if (State != IslandState.Expanded && e.Data.GetDataPresent(DataFormats.FileDrop)) { DropHint.Visibility = Visibility.Visible; e.Effects = DragDropEffects.Link; } };
            Island.DragLeave += (_, __) => DropHint.Visibility = Visibility.Collapsed;
            Island.Drop += OnDrop;

            // последняя вкладка прошлого запуска (если она существует и не скрыта)
            try
            {
                var last = AppSettings.Current.LastTab;
                if (!string.IsNullOrEmpty(last) && Array.IndexOf(TabOrder, last) >= 0 && !Helpers.IslandTabs.IsHidden(last)) _currentTab = last;
            }
            catch (Exception ex) { Journal.Debug("island", "последняя вкладка: " + ex.GetType().Name); }
            _ready = true;
            Journal.Mark("MainWindow: службы и обработчики готовы");

            Loaded += async (_, __) =>
            {
                Journal.Mark("Loaded");
                PlaceWindow();
                App.Trace("остров на экране: " + Left + "," + Top + ", экран " + SystemParameters.PrimaryScreenWidth + "×" + SystemParameters.PrimaryScreenHeight);
                Clock();
                _clock.Start();
                _topmost.Start();
                KeepOnTop();
                Helpers.FrameClock.MaxFps = AppSettings.Current.MaxFps;
                Helpers.FrameClock.Tick += Animate;

                ApplyAppearance();
                // отдаём кадр: остров рисуется первым, остальные службы запускаются следом
                await Dispatcher.Yield(DispatcherPriority.Background);
                Journal.Mark("первый кадр отдан");
                AppHost.Watchers.Start();
                AppHost.Vpn.Start();
                // Медиа и погода — сеть/WinRT: не ждём их, иначе всё ниже (вкладки, OLED, календарь) стояло бы в очереди за сетью, которой при загрузке Windows ещё нет
                _ = AppHost.Media.InitAsync().ContinueWith(_ => Journal.Mark("медиа готово"), TaskScheduler.Default);
                _ = AppHost.Notifications.StartAsync();
                _weatherTimer.Start();
                _steamTimer.Start();
                _ = Task.Run(DownloadWatch.Start);
                _ = Task.Run(() => SteamClientApi.Apply(AppSettings.Current.SteamExactSpeed)); // «точная скорость Steam» — тихо включает/выключает
                RefreshSteamDownload();
                _ = RefreshWeather().ContinueWith(_ => Journal.Mark("погода завершена (успех или ошибка)"));
                ApplyOledMode();
                UpdateService.StartAutoCheck();
                ObsService.StartMonitor();
                // заряд беспроводных мышей и наушников: Bluetooth и G HUB, раз в 5 минут в фоне
                try { DeviceBattery.Start(); } catch (Exception ex) { Journal.Warn("devbattery", "старт: " + ex.GetType().Name); }
                ObsService.Changed += () => Dispatcher.InvokeAsync(UpdateRecChip);
                // встроенная запись области: красная точка и таймер в чёлке, клик по ним — стоп
                RegionRecorder.StateChanged += () => Dispatcher.InvokeAsync(UpdateRecChip);
                RecChip.Cursor = Cursors.Hand; // клики разбирает OnIslandMouseDown: он срабатывает раньше и иначе раскрывал остров
                // Рабочий набор (память процесса) принудительно НЕ сбрасываем: раньше раз в 90 с Isle целиком уходил из RAM,
                // и первое раскрытие после простоя ждало возврата страниц — по журналу 650–740 мс вместо 20 мс.
                // календарь: напоминания о событиях плашкой и обновление подключённых календарей
                try { Services.CalendarService.Start(); } catch (Exception ex) { Journal.Warn("calendar", "старт: " + ex.Message); }
                // привязанный телефон: страничка-закладка должна открываться сразу, без захода во вкладку
                try { if (Services.PhoneLink.Paired) { Views.PhoneView.Hook(); Services.PhoneLink.StartIfPaired(); } } catch (Exception ex) { Journal.Warn("phone", "старт: " + ex.Message); }
                try { if (AppSettings.Current.CommandBarHotkey) Views.CommandBarWindow.Warmup(); } catch { }
                // прогрев (через 4 с, когда старт отыграл): устройство для скриншотов и первое увеличение окна острова —
                // иначе первый скриншот открывался на ~0,5 с дольше, а первое раскрытие тратило ~70 мс на рост окна
                var warm = new System.Windows.Threading.DispatcherTimer(System.Windows.Threading.DispatcherPriority.ApplicationIdle) { Interval = TimeSpan.FromSeconds(4) };
                warm.Tick += (_, __) =>
                {
                    warm.Stop();
                    try { Helpers.Comp.Prewarm(Dispatcher); } catch { }
                    try { if (State == IslandState.Collapsed && !_spActive) { FitWindowFull(); ScheduleFitShrink(); } } catch { }
                };
                warm.Start();
                App.Trace("все модули запущены");
                Journal.Mark("все модули запущены");
                // режим выреза: полоса сверху высотой со свёрнутую чёлку (в пикселях экрана)
                Helpers.NotchBar.Height = () =>
                {
                    var dev = PresentationSource.FromVisual(this)?.CompositionTarget?.TransformToDevice ?? Matrix.Identity;
                    double sc = Math.Clamp(AppSettings.Current.Scale, 0.7, 2.0); // конечный масштаб, а не текущий кадр анимации
                    return (int)Math.Ceiling((_collapsedH + 3) * sc * dev.M22); // +3: чёлка целиком внутри полосы, край ровный
                };
                Helpers.NotchBar.Update();
                ApplyTabs();
                // заранее создаём вкладки в простое — первое открытие без рывка
                // по одной вкладке на операцию: между ними интерфейс успевает отрисоваться (все разом подвешивали его на ~0,4 с при запуске)
                foreach (var t in TabOrder) { var tab = t; _ = Dispatcher.InvokeAsync(() => GetView(tab), DispatcherPriority.ApplicationIdle); }
            };
        }

        // ===================== Окно и Win32 =====================

        protected override void OnSourceInitialized(EventArgs e)
        {
            base.OnSourceInitialized(e);
            _hwnd = new WindowInteropHelper(this).Handle;
            _src = HwndSource.FromHwnd(_hwnd);
            var ex = Win32.GetWindowLong(_hwnd, Win32.GWL_EXSTYLE);
            // Без WS_EX_NOACTIVATE: активацию решаем сами в WM_MOUSEACTIVATE (клик в поле ввода — активируемся, иначе нет)
            Win32.SetWindowLong(_hwnd, Win32.GWL_EXSTYLE, (ex | Win32.WS_EX_TOOLWINDOW) & ~Win32.WS_EX_NOACTIVATE);
            _src.AddHook(WndProc);
            SetupGpuCompose();
            ApplyCaptureVisibility();
            AppHost.Clipboard.Attach(_src);

            ApplyHotkeys();
        }

        private sealed record HotkeySpec(int Id, string Name, string Value);

        private static List<HotkeySpec> HotkeySpecs(AppSettings s) => new()
        {
            new(HkToggle, "island", s.Hotkey), new(HkCommand, "command", s.HotkeyCommand),
            new(HkClipboard, "clipboard", s.HotkeyClipboard), new(HkShot, "screenshot", s.HotkeyScreenshot),
            new(HkVoice, "voice", s.HotkeyVoice), new(HkVoiceCmd, "voiceCommand", s.HotkeyVoiceCommand),
            new(HkRecord, "record", s.HotkeyRecord),
            new(0, "collapse", s.HotkeyCollapse)
        };

        /// <summary>Перерегистрировать горячие клавиши (например, после переключения Alt+Пробел в Настройках).</summary>
        public void ReapplyHotkeys() => ApplyHotkeys();

        private void ApplyHotkeys()
        {
            foreach (var id in _registeredHotkeys) Win32.UnregisterHotKey(_hwnd, id);
            _registeredHotkeys.Clear();
            foreach (var spec in HotkeySpecs(AppSettings.Current))
                if (spec.Id != 0 && TryParseHotkey(spec.Value, out uint modifiers, out uint key) && Win32.RegisterHotKey(_hwnd, spec.Id, modifiers | Win32.MOD_NOREPEAT, key))
                    _registeredHotkeys.Add(spec.Id);
            // командная строка: Alt+Пробел (занято другой программой — пишем в журнал и живём дальше)
            if (AppSettings.Current.CommandBarHotkey)
            {
                try
                {
                    if (Win32.RegisterHotKey(_hwnd, HkBar, Win32.MOD_ALT | Win32.MOD_NOREPEAT, 0x20 /* VK_SPACE */)) _registeredHotkeys.Add(HkBar);
                    else Journal.Warn("cmdbar", "Alt+Пробел не удалось зарегистрировать (занято другой программой)");
                }
                catch (Exception ex) { Journal.Error("cmdbar", ex); }
            }
            // Ctrl+Alt+Shift+S — позвать снежный бульдозер (как в Desktop Snow)
            try
            {
                if (Win32.RegisterHotKey(_hwnd, HkPlow, Win32.MOD_CONTROL | Win32.MOD_ALT | Win32.MOD_SHIFT | Win32.MOD_NOREPEAT, 0x53 /* S */)) _registeredHotkeys.Add(HkPlow);
                else Journal.Warn("snow", "Ctrl+Alt+Shift+S не удалось зарегистрировать (занято другой программой)");
            }
            catch (Exception ex) { Journal.Error("snow", ex); }
            ApplyPrintScreenHook();
            ApplyPrintScreenHotkey();
        }

        /// <summary>Вызвать снежный бульдозер: сгребёт снег с низа экрана и с окон.</summary>
        public void ClearSnow() { Journal.Info("snow", "бульдозер вызван вручную"); Snow.ClearSnow(); }

        // ---------- PrintScreen через Isle ----------
        // Обычная горячая клавиша не помогает: Windows 11 сама ловит PrintScreen и открывает «Ножницы» —
        // получалось два окна захвата сразу, медленно и вперемешку. Низкоуровневый перехват клавиатуры
        // забирает нажатие раньше Windows: «Ножницы» не открываются, сразу выделение области Isle.
        // Alt+PrintScreen и Win+PrintScreen не трогаем — они работают как в Windows.
        // Перехват живёт в отдельном потоке со своим циклом сообщений: если окно острова занято (анимации, отрисовка),
        // Windows не ждёт его и не «теряет» отпускание клавиш — раньше в играх могло казаться, что клавиша залипла.
        private volatile IntPtr _kbHook;
        private Win32.LowLevelKeyboardProc _kbProc;
        private System.Threading.Thread _kbThread;
        private uint _kbThreadId;

        private void ApplyPrintScreenHook()
        {
            // Перехват клавиатуры нужен всегда: по нему Caps Lock переключает плашку мгновенно.
            // PrintScreen он забирает себе, только если это включено в Настройках.
            bool want = true;
            if (want && _kbThread == null)
            {
                _kbProc = KeyboardHook;
                var ready = new System.Threading.ManualResetEventSlim();
                _kbThread = new System.Threading.Thread(() =>
                {
                    _kbThreadId = Win32.GetCurrentThreadId();
                    _kbHook = Win32.SetWindowsHookEx(13 /* WH_KEYBOARD_LL */, _kbProc, Win32.GetModuleHandle(null), 0);
                    ready.Set();
                    if (_kbHook == IntPtr.Zero) return;
                    while (Win32.GetMessage(out var m, IntPtr.Zero, 0, 0) > 0) { }
                    Win32.UnhookWindowsHookEx(_kbHook);
                    _kbHook = IntPtr.Zero;
                }) { IsBackground = true, Name = "Isle keyboard hook" };
                _kbThread.Start();
                // не дождались (тяжёлый старт) — поток всё равно поставит перехват позже; второй не запускаем
                if (ready.Wait(2000) && _kbHook == IntPtr.Zero) _kbThread = null;
            }
            else if (!want && _kbThread != null)
            {
                Win32.PostThreadMessage(_kbThreadId, 0x0012 /* WM_QUIT */, IntPtr.Zero, IntPtr.Zero);
                _kbThread.Join(1000);
                _kbThread = null;
                _kbHook = IntPtr.Zero;
            }
        }

        /// <summary>
        /// Запасной путь для PrintScreen. Пока впереди окно, запущенное от администратора, Windows не показывает
        /// перехвату клавиатуры ни одной клавиши — и сама клала в буфер снимок всего экрана. Горячая клавиша
        /// приходит и тогда. В обычных окнах перехват съедает нажатие раньше, поэтому дважды снимок не откроется.
        /// </summary>
        private void ApplyPrintScreenHotkey()
        {
            if (_registeredHotkeys.Remove(HkPrint)) Win32.UnregisterHotKey(_hwnd, HkPrint);
            if (!AppSettings.Current.PrintScreenIsle) return;
            if (Win32.RegisterHotKey(_hwnd, HkPrint, Win32.MOD_NOREPEAT, 0x2C /* VK_SNAPSHOT */)) _registeredHotkeys.Add(HkPrint);
            else Journal.Warn("hotkey", "PrintScreen не удалось зарегистрировать (занято другой программой) — поверх окон администратора снимок сделает Windows");
        }

        private volatile bool _capsKeyDown;

        private IntPtr KeyboardHook(int code, IntPtr wParam, IntPtr lParam)
        {
            if (code >= 0)
            {
                var k = System.Runtime.InteropServices.Marshal.PtrToStructure<Win32.KBDLLHOOKSTRUCT>(lParam);
                if (k.vkCode == 0x14)                                                          // VK_CAPITAL
                {
                    int m = wParam.ToInt32();
                    bool down = m == 0x0100 || m == 0x0104;
                    // нажатие (не автоповтор при удержании) — сообщаем сразу, не дожидаясь опроса
                    if (down && !_capsKeyDown) Dispatcher.BeginInvoke(new Action(() => AppHost.Watchers?.OnCapsKey()));
                    _capsKeyDown = down;
                }
                bool alt = (k.flags & 0x20) != 0;                                             // LLKHF_ALTDOWN
                bool win = (Win32.GetAsyncKeyState(0x5B) & 0x8000) != 0 || (Win32.GetAsyncKeyState(0x5C) & 0x8000) != 0;
                {
                    // сочетание смены раскладки (Alt+Shift, Ctrl+Shift, Win+Пробел): без него плашку раскладки не показываем —
                    // раньше она выскакивала сама, когда окно меняло раскладку без участия пользователя
                    int km = wParam.ToInt32();
                    if (km == 0x0100 || km == 0x0104)
                    {
                        uint v = k.vkCode;
                        bool shiftK = v == 0x10 || v == 0xA0 || v == 0xA1, ctrlK = v == 0x11 || v == 0xA2 || v == 0xA3, altK = v == 0x12 || v == 0xA4 || v == 0xA5;
                        bool shift = shiftK || (Win32.GetAsyncKeyState(0x10) & 0x8000) != 0;
                        bool ctrl = ctrlK || (Win32.GetAsyncKeyState(0x11) & 0x8000) != 0;
                        bool altNow = alt || altK;
                        if ((shift && (altNow || ctrl) && (shiftK || ctrlK || altK)) || (win && v == 0x20))
                        {
                            Services.SystemWatchers.LayoutKeysAt = DateTime.UtcNow.Ticks;
                            AppHost.Watchers?.PokeLanguage(); // раскладка вот-вот сменится — несколько секунд читаем её часто
                        }
                    }
                }
                if (k.vkCode == 0x2C && !alt && !win && AppSettings.Current.PrintScreenIsle)  // VK_SNAPSHOT
                {
                    int msg = wParam.ToInt32();
                    if (msg == 0x0100 || msg == 0x0104) Dispatcher.BeginInvoke(new Action(() => _ = Tools.RegionShot())); // WM_KEYDOWN / WM_SYSKEYDOWN
                    return new IntPtr(1); // Windows эту клавишу уже не увидит — «Ножницы» не откроются
                }
            }
            return Win32.CallNextHookEx(_kbHook, code, wParam, lParam);
        }

        // ---------- приветствие: пока идёт знакомство, чёлки нет; в конце окно «прилетает» на её место ----------
        private bool _welcomeHidden;

        /// <summary>Спрятать чёлку на время знакомства (или вернуть, если знакомство закрыли без анимации).</summary>
        public void HideForWelcome(bool hide)
        {
            if (hide == _welcomeHidden) return;
            _welcomeHidden = hide;
            Root.BeginAnimation(OpacityProperty, null);
            if (hide)
            {
                if (State == IslandState.Expanded) Collapse();
                Root.Opacity = 0;
                Root.IsHitTestVisible = false;
            }
            else
            {
                Root.IsHitTestVisible = true;
                Root.BeginAnimation(OpacityProperty, new DoubleAnimation(1, TimeSpan.FromMilliseconds(280)));
            }
            Journal.Info("welcome", hide ? "чёлка спрятана на время знакомства" : "чёлка возвращена");
        }

        /// <summary>Где свёрнутая чёлка на экране (физические пиксели) и радиус её нижних углов в пикселях.</summary>
        public Rect IslandScreenRect(out double radiusPx)
        {
            var tl = Island.PointToScreen(new Point(0, 0));
            var br = Island.PointToScreen(new Point(Island.ActualWidth, Island.ActualHeight));
            radiusPx = Island.CornerRadius.BottomLeft * (br.X - tl.X) / Math.Max(1, Island.ActualWidth);
            // свёрнутая чёлка всегда прилегает к верху экрана: если она сейчас сдвинута (спрятана, пружинит) —
            // берём её место у края окна, иначе пилюля приветствия улетала за верх экрана
            double top = PointToScreen(new Point(0, 0)).Y;
            return new Rect(tl.X, top, br.X - tl.X, br.Y - tl.Y);
        }

        /// <summary>
        /// Пилюля приветствия «прилипла»: чёлка проявляется на её месте, пружинит от удара (sx×sy → 1 за ms,
        /// та же пружинка, что рисует пилюля, — подмена незаметна), Клоди радуется.
        /// </summary>
        public void LandFromWelcome(double sx = 1.07, double sy = 0.86, int ms = 900)
        {
            _welcomeHidden = false;
            Root.BeginAnimation(OpacityProperty, null);
            Root.Opacity = 1;
            Root.IsHitTestVisible = true;
            Squash(sx, sy, ms);
            // Клоди проявляется на чёлке медленно — уже после того, как она «примагнитилась»
            var appear = new DoubleAnimationUsingKeyFrames { Duration = TimeSpan.FromMilliseconds(1700) };
            appear.KeyFrames.Add(new DiscreteDoubleKeyFrame(0, KeyTime.FromTimeSpan(TimeSpan.Zero)));
            appear.KeyFrames.Add(new DiscreteDoubleKeyFrame(0, KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(350))));
            appear.KeyFrames.Add(new EasingDoubleKeyFrame(1, KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(1700)), new SineEase { EasingMode = EasingMode.EaseInOut }));
            appear.Completed += (_, __) => { Buddy.BeginAnimation(OpacityProperty, null); Eyes.BeginAnimation(OpacityProperty, null); };
            Buddy.BeginAnimation(OpacityProperty, appear);
            Eyes.BeginAnimation(OpacityProperty, appear);
            Buddy.ForceActivity(3, 2.2); // Клоди машет: «привет!»
            Buddy.Cheer();
            Edge.DropBead();
            Journal.Info("welcome", "чёлка прилетела на место");
        }

        /// <summary>
        /// Чёлка пружинит, как от лёгкого удара: сплющивается до sx×sy и упруго возвращается.
        /// Пружинка ставится ВМЕСТЕ со сдвигом SlideT (им чёлка прячется в OLED-режиме), а не вместо него.
        /// </summary>
        private void Squash(double sx, double sy, int ms)
        {
            var st = new ScaleTransform(sx, sy);
            Scaler.RenderTransformOrigin = new Point(0.5, 0);
            if (Scaler.RenderTransform is TransformGroup tg && tg.Children.Count == 2 && tg.Children[0] is ScaleTransform)
                tg.Children[0] = st;
            else
            {
                var group = new TransformGroup();
                group.Children.Add(st);
                group.Children.Add(SlideT);
                Scaler.RenderTransform = group;
            }
            var spring = new Helpers.Spring { Damping = 6.5, Frequency = 13 };
            st.BeginAnimation(ScaleTransform.ScaleXProperty, new DoubleAnimation(1, TimeSpan.FromMilliseconds(ms)) { EasingFunction = spring });
            st.BeginAnimation(ScaleTransform.ScaleYProperty, new DoubleAnimation(1, TimeSpan.FromMilliseconds(ms)) { EasingFunction = spring });
        }

        /// <summary>Снимок долетел до чёлки — она «проглатывает» его: лёгкий упругий толчок и капля снизу.</summary>
        public void Gulp()
        {
            if (_welcomeHidden || State == IslandState.Expanded) return;
            Squash(1.05, 0.9, 700);
            Edge.DropBead();
        }

        // ---------- плавность, когда видеокарта занята игрой ----------
        // Окно чёлки прозрачное: каждый кадр Windows забирает из видеокарты в обычную память. Когда игра грузит
        // видеокарту на 100%, чёлка ждёт своей очереди и раскрывается с 2–3 кадрами в секунду. Маленькое окно
        // процессор рисует легко — поэтому, пока видеокарта занята, рисуем процессором.

        private bool _softRender;
        private System.Windows.Media.Effects.Effect _shadowEffect;
        private DateTime _softUntil = DateTime.MinValue; // до какого времени держать процессор после медленного раскрытия
        private bool _expandWarm;    // первое раскрытие (прогрев) уже было
        private int _slowExpands;    // медленных раскрытий подряд
        private readonly Helpers.FrameMeter _expandMeter = new();
        private DispatcherTimer _expandMeterStop;

        /// <summary>Чёлка рисуется процессором — видеокарта занята (игра). Полёт снимка тогда тоже идёт процессором.</summary>
        public bool SoftRender => _softRender;

        /// <summary>Применить настройку «Ускорение видеокартой»: «Всегда» — сразу вернуть отрисовку видеокартой.</summary>
        public void ApplyGpuRender()
        {
            if (AppSettings.Current.GpuRender == "auto") return;
            _softUntil = DateTime.MinValue;
            _slowExpands = 0;
            SetSoftRender(false, "настройка «Ускорение видеокартой: всегда»");
        }

        private void SetSoftRender(bool soft, string why)
        {
            // «Всегда»: на столе не уходим на программную отрисовку (она давала микрозависания); в игре выбора нет — см. RenderForGame
            if (soft && !_gameCpu && AppSettings.Current.GpuRender != "auto") return;
            if (!soft && _gameCpu) return;
            // недавно было медленное раскрытие — держим процессор, пока не пройдут 10 минут
            if (!soft && DateTime.Now < _softUntil) return;
            if (soft == _softRender) return;
            try
            {
                if (PresentationSource.FromVisual(this) is HwndSource hs && hs.CompositionTarget != null)
                {
                    hs.CompositionTarget.RenderMode = soft ? RenderMode.SoftwareOnly : RenderMode.Default;
                    _softRender = soft;
                    Helpers.IslandFx.Calm = soft;
                    // мягкая тень под чёлкой пересчитывается каждый кадр раскрытия — пока идёт игра, без неё
                    if (soft) { _shadowEffect ??= IslandShadow.Effect; IslandShadow.Effect = null; }
                    else if (_shadowEffect != null) IslandShadow.Effect = _shadowEffect;
                    Journal.Info("render", "чёлка: отрисовка " + (soft ? "процессором" : "видеокартой") + " — " + why);
                }
            }
            catch (Exception ex) { Journal.Warn("render", "не удалось сменить отрисовку: " + ex.Message); }
        }

        private bool _gameCpu; // идёт игра (или только что свернули) — рисуем процессором при любой настройке
        private DispatcherTimer _gameCpuOff;

        /// <summary>
        /// Игра забирает видеокарту целиком, и чёлка на ней ждёт своей очереди (в журнале было 12 к/с при 0,08 мс своей работы).
        /// Процессором то же окно без тени рисуется плавно, поэтому переключаемся сразу, не дожидаясь медленного раскрытия.
        /// Обратно — через 15 с: после Alt+Tab игра ещё грузит видеокарту, да и дёргать отрисовку туда-сюда незачем.
        /// </summary>
        private void RenderForGame(bool game)
        {
            _gameCpuOff?.Stop();
            if (game)
            {
                _gameCpu = true;
                SetSoftRender(true, "идёт игра");
                return;
            }
            if (_gameCpuOff == null)
            {
                _gameCpuOff = new DispatcherTimer { Interval = TimeSpan.FromSeconds(15) };
                _gameCpuOff.Tick += (_, __) => { _gameCpuOff.Stop(); _gameCpu = false; SetSoftRender(false, "игра закончилась"); };
            }
            _gameCpuOff.Start();
        }

        private string _announcedGame;
        private DateTime _gameSeen;

        /// <summary>Игра началась — чёлка выезжает (и в OLED-режиме) с плашкой «Игровой режим». После Alt+Tab в ту же игру не повторяем.</summary>
        private void AnnounceGame()
        {
            if (!AppSettings.Current.LoadInGames) return;
            string name = AppHost.Watchers?.GameProcess ?? "";
            bool again = name == _announcedGame && DateTime.Now - _gameSeen < TimeSpan.FromMinutes(10);
            _announcedGame = name; _gameSeen = DateTime.Now;
            if (again) return;
            ToastBus.Show(new Toast
            {
                Title = "Игровой режим", Subtitle = AppSettings.Current.OledMode ? "Наведи на верх экрана — покажу нагрузку" : "Показываю нагрузку ПК", Icon = Icons.Gamepad, On = true,
                ReplaceKey = "game", Important = true, Duration = TimeSpan.FromSeconds(2.8)
            });
        }

        /// <summary>Замер раскрытия: если кадров мало (видеокарта занята), переходим на процессор на 10 минут.</summary>
        private void MeasureExpand()
        {
            _expandMeter.Start();
            _expandMeterStop?.Stop();
            _expandMeterStop = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(650) };
            _expandMeterStop.Tick += (_, __) =>
            {
                _expandMeterStop.Stop();
                var (fps, _, text) = _expandMeter.StopStats();
                Journal.Info("render", "раскрытие (" + (_softRender ? "процессор" : "видеокарта") + "): " + text);
                // первое раскрытие после запуска всегда медленное (программа «прогревается») — его не считаем
                if (!_expandWarm) { _expandWarm = true; return; }
                bool fullscreen = AppHost.Watchers?.IsFullscreen ?? false;
                if (!_softRender && fps > 0 && fps < 20) _slowExpands++; else if (fps >= 20) _slowExpands = 0;
                // видеокарта занята: в игре хватает одного медленного раскрытия, на обычном столе — двух подряд
                if (!_softRender && _slowExpands >= (fullscreen ? 1 : 2))
                {
                    _slowExpands = 0;
                    _softUntil = DateTime.Now.AddMinutes(fullscreen ? 10 : 3);
                    SetSoftRender(true, "раскрытие шло " + Math.Round(fps) + " к/с — видеокарта занята (на " + (fullscreen ? 10 : 3) + " мин)");
                }
                else if (_softRender && DateTime.Now >= _softUntil && !(AppHost.Watchers?.IsFullscreen ?? false))
                    SetSoftRender(false, "видеокарта снова свободна");
            };
            _expandMeterStop.Start();
        }

        /// <summary>Включить/выключить PrintScreen через Isle. false — Windows не дала поставить перехват.</summary>
        public bool SetPrintScreen(bool on)
        {
            AppSettings.Current.PrintScreenIsle = on;
            ApplyPrintScreenHook();
            bool ok = !on || _kbHook != IntPtr.Zero;
            if (!ok) AppSettings.Current.PrintScreenIsle = false;
            ApplyPrintScreenHotkey();
            AppSettings.Current.Save();
            return ok;
        }

        public bool TrySetHotkey(string name, string gesture, out string error)
        {
            error = null;
            // пустое — сочетание убрано совсем: команда не вызывается с клавиатуры
            if (string.IsNullOrWhiteSpace(gesture))
            {
                var all = HotkeySpecs(AppSettings.Current);
                if (!all.Any(b => b.Name == name)) { error = "Неизвестная команда."; return false; }
                SetHotkeyValue(AppSettings.Current, name, "");
                ApplyHotkeys();
                AppSettings.Current.Save();
                Journal.Info("hotkeys", "убрано сочетание: " + name);
                return true;
            }
            if (!TryParseHotkey(gesture, out uint mods, out uint key, name == "collapse"))
            { error = name == "collapse" ? "Выбери Esc, F1–F24 или сочетание с Ctrl, Alt, Shift или Win." : "Выбери сочетание из клавиши и хотя бы одного модификатора (Ctrl, Alt, Shift или Win)."; return false; }
            var settings = AppSettings.Current;
            var bindings = HotkeySpecs(settings);
            foreach (var b in bindings.Where(b => b.Name != name))
                if (TryParseHotkey(b.Value, out uint otherMods, out uint otherKey, b.Name == "collapse") && mods == otherMods && key == otherKey)
                { error = "Это сочетание уже назначено: " + b.Value; return false; }

            var spec = bindings.FirstOrDefault(b => b.Name == name);
            if (spec == null) { error = "Неизвестная команда."; return false; }
            string old = spec.Value;
            SetHotkeyValue(settings, name, gesture);
            if (spec.Id == 0) { settings.Save(); return true; }
            ApplyHotkeys();
            if (!_registeredHotkeys.Contains(spec.Id))
            {
                SetHotkeyValue(settings, name, old);
                ApplyHotkeys();
                error = "Windows не смог зарегистрировать это сочетание. Возможно, его заняло другое приложение.";
                return false;
            }
            settings.Save();
            return true;
        }

        private static void SetHotkeyValue(AppSettings s, string name, string value)
        {
            switch (name)
            {
                case "island": s.Hotkey = value; break;
                case "command": s.HotkeyCommand = value; break;
                case "clipboard": s.HotkeyClipboard = value; break;
                case "screenshot": s.HotkeyScreenshot = value; break;
                case "voice": s.HotkeyVoice = value; break;
                case "voiceCommand": s.HotkeyVoiceCommand = value; break;
                case "record": s.HotkeyRecord = value; break;
                case "collapse": s.HotkeyCollapse = value; break;
            }
        }

        private static bool TryParseHotkey(string gesture, out uint modifiers, out uint key, bool allowNoModifier = false)
        {
            modifiers = 0; key = 0;
            if (string.IsNullOrWhiteSpace(gesture)) return false;
            var parts = gesture.Split('+', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);
            if (parts.Length < (allowNoModifier ? 1 : 2)) return false;
            Key parsed = Key.None;
            for (int i = 0; i < parts.Length; i++)
            {
                switch (parts[i].ToLowerInvariant())
                {
                    case "ctrl": case "control": modifiers |= Win32.MOD_CONTROL; continue;
                    case "alt": modifiers |= Win32.MOD_ALT; continue;
                    case "shift": modifiers |= Win32.MOD_SHIFT; continue;
                    case "win": case "windows": modifiers |= Win32.MOD_WIN; continue;
                }
                if (parsed != Key.None || !Enum.TryParse(parts[i], true, out parsed) || parsed == Key.None || parsed == Key.System) return false;
            }
            if (parsed == Key.None || (!allowNoModifier && modifiers == 0)) return false;
            // одиночная клавиша (для «свернуть») — только Esc или F1–F24: буква или пробел мешали бы печатать в острове
            if (modifiers == 0 && parsed != Key.Escape && !(parsed >= Key.F1 && parsed <= Key.F24)) return false;
            key = (uint)KeyInterop.VirtualKeyFromKey(parsed);
            return key is > 0 and <= 0xFF;
        }

        private static bool MatchesCollapseHotkey(KeyEventArgs e)
        {
            if (!TryParseHotkey(AppSettings.Current.HotkeyCollapse, out uint required, out uint key, true)) return false;
            var pressed = e.Key == Key.System ? e.SystemKey : e.Key;
            uint actual = 0;
            var modifiers = Keyboard.Modifiers;
            if (modifiers.HasFlag(ModifierKeys.Control)) actual |= Win32.MOD_CONTROL;
            if (modifiers.HasFlag(ModifierKeys.Alt)) actual |= Win32.MOD_ALT;
            if (modifiers.HasFlag(ModifierKeys.Shift)) actual |= Win32.MOD_SHIFT;
            if (modifiers.HasFlag(ModifierKeys.Windows)) actual |= Win32.MOD_WIN;
            return key == (uint)KeyInterop.VirtualKeyFromKey(pressed) && required == actual;
        }

        protected override void OnClosed(EventArgs e)
        {
            Helpers.FrameClock.Tick -= Animate;
            foreach (var id in _registeredHotkeys) Win32.UnregisterHotKey(_hwnd, id);
            if (_kbHook != IntPtr.Zero) { Win32.UnhookWindowsHookEx(_kbHook); _kbHook = IntPtr.Zero; }
            if (_displaySettingsHandler != null) { Microsoft.Win32.SystemEvents.DisplaySettingsChanged -= _displaySettingsHandler; _displaySettingsHandler = null; }
            if (_powerPlaceHandler != null) { Microsoft.Win32.SystemEvents.PowerModeChanged -= _powerPlaceHandler; _powerPlaceHandler = null; }
            if (_unlockHandler != null) { Microsoft.Win32.SystemEvents.SessionSwitch -= _unlockHandler; _unlockHandler = null; }
            _placeSoon.Stop();
            if (_snowPowerHandler != null) { Microsoft.Win32.SystemEvents.PowerModeChanged -= _snowPowerHandler; _snowPowerHandler = null; }
            if (_snowPrefHandler != null) { Microsoft.Win32.SystemEvents.UserPreferenceChanged -= _snowPrefHandler; _snowPrefHandler = null; }
            _snowSeasonTimer?.Stop();
            StopWeatherNetworkWatch();
            AppHost.Audio?.Dispose();
            AppHost.Spectrum?.Dispose();
            base.OnClosed(e);
        }

        private IntPtr WndProc(IntPtr hwnd, int msg, IntPtr w, IntPtr l, ref bool handled)
        {
            if (msg == 0x0021) // WM_MOUSEACTIVATE
            {
                handled = true;
                var fg = Win32.GetForegroundWindow();
                if (fg != _hwnd && fg != IntPtr.Zero) PreviousForeground = fg;
                // MA_ACTIVATE = 1, MA_NOACTIVATE = 3: окно не крадёт фокус, если кликнули не в поле ввода
                return new IntPtr(ClickIsOnTextInput() ? 1 : 3);
            }
            if (msg == Win32.WM_HOTKEY)
            {
                handled = true;
                Journal.Info("hotkey", "хоткей id=" + w.ToInt32() + (w.ToInt32() switch
                {
                    HkToggle => " (показать/скрыть)", HkCommand => " (команда)", HkClipboard => " (буфер)", HkVoice => " (голос в текст)",
                    HkVoiceCmd => " (голосовая команда)", HkShot => " (снимок)", HkPrint => " (PrintScreen)", HkRecord => " (запись видео)", HkBar => " (командная строка)", HkPlow => " (снежный бульдозер)", _ => ""
                }));
                switch (w.ToInt32())
                {
                    case HkToggle:
                        if (AlarmService.Ringing) { AlarmService.Stop(); break; } // Ctrl+Alt+Пробел выключает звонок
                        if (State == IslandState.Expanded) Collapse(); else { Expand(null); FocusIsland(); }
                        break;
                    case HkCommand:
                        Expand("home"); FocusIsland();
                        (GetView("home") as Views.HomeView)?.FocusCommand();
                        break;
                    case HkClipboard:
                        Expand("clip"); FocusIsland();
                        (GetView("clip") as Views.ClipboardView)?.FocusSearch();
                        break;
                    case HkVoice:
                        AppHost.Voice.Toggle();
                        break;
                    case HkVoiceCmd:
                        VoiceCommandKey();
                        break;
                    case HkRecord:
                        Tools.Record();
                        break;
                    case HkBar:
                        Views.CommandBarWindow.Toggle();
                        break;
                    case HkPlow:
                        ClearSnow();
                        break;
                    case HkShot:
                    case HkPrint:
                        _ = Tools.RegionShot();
                        break;
                }
            }
            return IntPtr.Zero;
        }

        /// <summary>Оставлено для совместимости: активацией теперь управляет WM_MOUSEACTIVATE.</summary>
        private void MakeNoActivate(bool on) { }

        private bool ClickIsOnTextInput()
        {
            try
            {
                if (!Win32.GetCursorPos(out var p)) return false;
                var pt = Root.PointFromScreen(new Point(p.X, p.Y));
                var hit = Root.InputHitTest(pt) as DependencyObject;
                return FindParent<System.Windows.Controls.Primitives.TextBoxBase>(hit) != null || FindParent<PasswordBox>(hit) != null;
            }
            catch { return false; }
        }

        /// <summary>Даём окну фокус клавиатуры (нужно, чтобы печатать в полях).</summary>
        public void FocusIsland()
        {
            var fg = Win32.GetForegroundWindow();
            if (fg != _hwnd && fg != IntPtr.Zero) PreviousForeground = fg;
            MakeNoActivate(false);
            Activate();
            Win32.ForceForeground(_hwnd); // без этого Windows часто не даёт печатать в остров
        }

        private bool _displayHooked;
        private EventHandler _displaySettingsHandler; // храним, чтобы отписаться при закрытии (событие статическое, живёт дольше окна)

        private readonly DispatcherTimer _placeSoon = new();
        private Microsoft.Win32.PowerModeChangedEventHandler _powerPlaceHandler;
        private Microsoft.Win32.SessionSwitchEventHandler _unlockHandler;

        /// <summary>Отложенное PlaceWindow: серия событий (экран, DPI, сон) даёт одно размещение, а не пять подряд.</summary>
        private void PlaceSoon(int ms)
        {
            _placeSoon.Stop();
            _placeSoon.Interval = TimeSpan.FromMilliseconds(ms);
            _placeSoon.Start();
        }

        private void PlaceWindow()
        {
            if (!_displayHooked)
            {
                _displayHooked = true;
                // сменили разрешение, монитор или масштаб — чёлка должна остаться сверху по центру
                // Windows шлёт DisplaySettingsChanged пачкой (смена режима, подключение монитора) — склеиваем в одно размещение
                _placeSoon.Tick += (_, __) => { _placeSoon.Stop(); if (IsLoaded) PlaceWindow(); };
                _displaySettingsHandler = (_, __) => Dispatcher.BeginInvoke(new Action(() => PlaceSoon(400)));
                Microsoft.Win32.SystemEvents.DisplaySettingsChanged += _displaySettingsHandler;
                // после сна и разблокировки мониторы пересчитываются не сразу: остров мог остаться на старом месте/масштабе
                _powerPlaceHandler = (_, e) => { if (e.Mode == Microsoft.Win32.PowerModes.Resume) Dispatcher.BeginInvoke(new Action(() => PlaceSoon(1500))); };
                Microsoft.Win32.SystemEvents.PowerModeChanged += _powerPlaceHandler;
                _unlockHandler = (_, e) => { if (e.Reason == Microsoft.Win32.SessionSwitchReason.SessionUnlock) Dispatcher.BeginInvoke(new Action(() => PlaceSoon(800))); };
                Microsoft.Win32.SystemEvents.SessionSwitch += _unlockHandler;
                DpiChanged += (_, __) => PlaceSoon(150);
            }
            // размер окна в DIP не меняется, но физический (и Left) зависит от монитора/DPI — пересчитываем
            // ширина окна постоянная (полная под масштаб), меняется только высота (MainWindow.Fit.cs) — центруем как раньше
            Width = FullW * FitScale;
            if (_winDip.Height > 0) Height = _winDip.Height;
            _winDip = new Size(Width, Height);
            Left = SystemParameters.PrimaryScreenWidth / 2 - Width / 2;
            Top = 0;
        }

        private void OnIslandMouseDown(object sender, MouseButtonEventArgs e)
        {
            // своя запись экрана: клик по плашке REC — стоп, по динамику/микрофону — заглушить/вернуть.
            // Обрабатываем здесь, до раскрытия острова (раньше клик раскрывал остров, и до таймера не доходил)
            if (RegionRecorder.Current is { } rec && State != IslandState.Expanded && RecHit(e.GetPosition(RecChip)) is { } hit)
            {
                e.Handled = true;
                if (hit == RecMic) rec.SetMic(!rec.MicOn);
                else if (hit == RecSys) rec.SetSystemAudio(!rec.SysOn);
                else if (hit == RecResume) rec.Resume();
                else { Journal.Info("record", (rec.Paused ? "стоп" : "пауза") + ": клик по плашке в чёлке"); Tools.Record(); } // сначала пауза, второй клик — стоп
                return;
            }
            // у плашки своё действие по клику (обновление и т. п.)
            if (State == IslandState.Toast && !AlarmService.Ringing && _currentToast?.OnClick is Action onClick
                && FindParent<Button>(e.OriginalSource as DependencyObject) == null)
            {
                _toastTimer.Stop();
                NextToast();
                try { onClick(); } catch (Exception ex) { App.Log("клик по плашке: " + ex.Message); }
                e.Handled = true;
                return;
            }
            // уведомление с кодом / ссылкой / загрузкой: клик делает именно это, остальное — открыть приложение
            if (State == IslandState.Toast && !AlarmService.Ringing && _currentToast is { Kind: ToastKind.Notification } nt
                && (nt.CopyCode != null || nt.OpenUrl != null || nt.OpenFolderPath != null)
                && FindParent<Button>(e.OriginalSource as DependencyObject) == null)
            {
                _toastTimer.Stop();
                NextToast();
                try
                {
                    if (nt.CopyCode != null)
                    {
                        ClipboardService.SetText(nt.CopyCode);
                        ToastBus.Show(new Toast { Kind = ToastKind.Success, Title = "Код скопирован", Icon = Icons.Check, ReplaceKey = "notif-code", Important = true, Duration = TimeSpan.FromSeconds(1.5) });
                        Journal.Debug("notify", "клик: код скопирован");
                    }
                    else if (nt.OpenUrl != null && Uri.TryCreate(nt.OpenUrl, UriKind.Absolute, out var uri) && (uri.Scheme == "http" || uri.Scheme == "https"))
                    {
                        Isle.Services.SystemControls.Start(new System.Diagnostics.ProcessStartInfo(uri.AbsoluteUri) { UseShellExecute = true });
                        Journal.Debug("notify", "клик: открыта ссылка");
                    }
                    else if (nt.OpenFolderPath != null && System.IO.Directory.Exists(nt.OpenFolderPath))
                    {
                        Isle.Services.SystemControls.Start(new System.Diagnostics.ProcessStartInfo("explorer.exe", "\"" + nt.OpenFolderPath + "\"") { UseShellExecute = true });
                        Journal.Debug("notify", "клик: открыта папка загрузок");
                    }
                    else if (!string.IsNullOrEmpty(nt.FilePath) && File.Exists(nt.FilePath))
                    {
                        ShowInExplorer(nt.FilePath);   // «запись сохранена» и т. п. — файл выделен в проводнике
                        Journal.Debug("notify", "клик: показан файл из уведомления");
                    }
                    else if (!string.IsNullOrEmpty(nt.FolderPath) && Directory.Exists(nt.FolderPath))
                    {
                        Isle.Services.SystemControls.Start(new System.Diagnostics.ProcessStartInfo("explorer.exe", "\"" + nt.FolderPath + "\"") { UseShellExecute = true });
                        Journal.Debug("notify", "клик: открыта папка из уведомления");
                    }
                    else if (nt.LaunchAppId != null) NotificationApps.Activate(nt.LaunchAppId, nt.Title, nt.LaunchArgs, nt.AppName);
                }
                catch (Exception ex) { App.Log("клик по уведомлению: " + ex.Message); }
                e.Handled = true;
                return;
            }
            // клик по уведомлению другого приложения — открываем это приложение
            if (State == IslandState.Toast && !AlarmService.Ringing && _currentToast?.LaunchAppId is string appId
                && FindParent<Button>(e.OriginalSource as DependencyObject) == null)
            {
                NotificationApps.Activate(appId, _currentToast.Title, _currentToast.LaunchArgs, _currentToast.AppName); // окно уже запущенного приложения, иначе запуск; с телефона — «Связь с телефоном»
                _toastTimer.Stop();
                NextToast();
                e.Handled = true;
                return;
            }
            if (AlarmService.Ringing && State != IslandState.Expanded)
            {
                if (FindParent<Button>(e.OriginalSource as DependencyObject) != null) return; // «Ещё раз» / ✓ — пусть сработает кнопка
                AlarmService.Stop(); // клик по звенящей чёлке (в любом виде) — выключить будильник
                e.Handled = true;
                return;
            }
            if (State != IslandState.Expanded)
            {
                if (FindParent<Button>(e.OriginalSource as DependencyObject) != null) return; // кнопки мини-плеера
                // клик по Клоди — он реагирует, а чёлка не раскрывается (раскрыть — клик в любом другом месте)
                if (FindParent<Helpers.Character>(e.OriginalSource as DependencyObject) is Helpers.Character buddy)
                {
                    buddy.Poke();
                    Journal.Debug("island", "тык по Клоди");
                    e.Handled = true;
                    return;
                }
                // таймер в чёлке: раскрываем сразу на вкладке «Заметки и таймер»
                Expand(TimerRow.Visibility == Visibility.Visible && !Helpers.IslandTabs.IsHidden("notes") ? "notes" : null);
                e.Handled = true;
                return;
            }
            if (!IsActive)
            {
                // Фокус берём только если кликнули в поле ввода — иначе кнопки работают без перехвата фокуса.
                var d = e.OriginalSource as DependencyObject;
                Control input = (Control)FindParent<System.Windows.Controls.Primitives.TextBoxBase>(d) ?? FindParent<PasswordBox>(d);
                if (input != null)
                {
                    FocusIsland();
                    Dispatcher.InvokeAsync(() => input.Focus(), DispatcherPriority.Input);
                }
            }
        }

        private void OnIslandRightClick(object sender, MouseButtonEventArgs e)
        {
            if (State == IslandState.Expanded) return;
            var menu = new ContextMenu();
            var open = new MenuItem { Header = "Открыть" };
            open.Click += (_, __) => Expand(null);
            var settings = new MenuItem { Header = "Настройки" };
            settings.Click += (_, __) => OpenSettings();
            // знакомство можно пройти снова в любой момент
            var welcome = new MenuItem { Header = "Знакомство" };
            welcome.Click += (_, __) => { Journal.Info("welcome", "открыто из меню чёлки"); try { Views.WelcomeWindow.ShowOnce(); } catch (Exception ex) { App.Log("welcome: " + ex); } };
            var exit = new MenuItem { Header = "Выйти из Isle" };
            exit.Click += (_, __) => Application.Current.Shutdown();
            menu.Items.Add(open);
            menu.Items.Add(settings);
            menu.Items.Add(welcome);
            var plow = new MenuItem { Header = "Убрать снег бульдозером" };
            plow.Click += (_, __) => ClearSnow();
            menu.Items.Add(plow);
            menu.Items.Add(new Separator());
            menu.Items.Add(exit);
            menu.IsOpen = true;
            e.Handled = true;
        }

        private static T FindParent<T>(DependencyObject d) where T : DependencyObject
        {
            while (d != null)
            {
                if (d is T t) return t;
                d = d is Visual || d is System.Windows.Media.Media3D.Visual3D ? VisualTreeHelper.GetParent(d) : LogicalTreeHelper.GetParent(d);
            }
            return null;
        }

        // ===================== Состояния =====================

        public void Expand(string tab)
        {
            // замер шагов раскрытия: в журнал — только если всё вместе дольше 40 мс (первое открытие после простоя)
            _amT = _amT0 = System.Diagnostics.Stopwatch.GetTimestamp(); _amSlow = null;
            try { ExpandCore(tab); }
            finally
            {
                double ms = (System.Diagnostics.Stopwatch.GetTimestamp() - _amT0) * 1000.0 / System.Diagnostics.Stopwatch.Frequency;
                if (ms > 40 && Journal.Verbose) Journal.Debug("frame", "долгое раскрытие " + Math.Round(ms) + " мс: " + (_amSlow ?? "без явного виновника"));
                _amT = System.Diagnostics.Stopwatch.GetTimestamp();
            }
        }

        private void ExpandCore(string tab)
        {
            Journal.Info("island", "развернуть" + (tab != null ? " на вкладке " + tab : "") + " (было " + State + ")");
            if (tab == "settings") { OpenSettings(); return; }
            if (_welcomeHidden) return; // идёт знакомство — чёлка появится в его конце
            GlowStatus(null); // панель раскрывается — цветная подсветка всплывашки не нужна
            _leaveClose.Stop();
            _oledHide.Stop();
            if (_oledHidden) OledReveal(false);
            AnimMark("OLED");
            SnowBurstSoon(true); // с нового широкого края «стряхивается» горсть снега
            var fg = Win32.GetForegroundWindow();
            if (fg != _hwnd && fg != IntPtr.Zero) PreviousForeground = fg;

            if (tab != null) SelectTab(tab);
            else if (TabHost.Content == null) SelectTab(_currentTab);
            AnimMark("вкладка");

            if (State == IslandState.Expanded) return;
            _toastTimer.Stop();
            State = IslandState.Expanded;
            CollapsedView.BeginAnimation(OpacityProperty, null); CollapsedView.Opacity = 1; // могли прервать сворачивание на середине
            CollapsedView.Visibility = Visibility.Collapsed;
            ExpandedView.Visibility = Visibility.Visible;
            ExpandedView.CacheMode = null; // могла остаться от прерванного сворачивания
            Island.CornerRadius = new CornerRadius(0, 0, 40, 40); // раскрытая панель — нижние углы 40
            DropHint.CornerRadius = IslandShadow.CornerRadius = Island.CornerRadius; // тень с тем же скруглением, иначе её угол торчит из-под острова
            _collapseVersion++;
            MoveTabIndicator(TabButton(_currentTab), false);
            AnimMark("подготовка");
            FitWindowFull(); // окно растёт сразу, ДО пружины раскрытия
            AnimMark("размер окна");
            AnimateSize(ExpandedSize.Width, ExpandedSize.Height, 620, spring: true);
            MeasureExpand();
            // содержимое проявляется из лёгкого размытия и чуть «подрастает»
            var st = new ScaleTransform(0.95, 0.95);
            ExpandedView.RenderTransformOrigin = new Point(0.5, 0);
            ExpandedView.RenderTransform = st;
            var dur = TimeSpan.FromMilliseconds(250);
            var begin = TimeSpan.FromMilliseconds(50);
            var ease = new CubicEase { EasingMode = EasingMode.EaseOut };
            st.BeginAnimation(ScaleTransform.ScaleXProperty, new DoubleAnimation(1, dur) { BeginTime = begin, EasingFunction = ease });
            st.BeginAnimation(ScaleTransform.ScaleYProperty, new DoubleAnimation(1, dur) { BeginTime = begin, EasingFunction = ease });
            // размытия больше нет: на всю панель оно давало рывки даже на видеокарте (окно с прозрачностью перерисовывается целиком)
            ExpandedView.Effect = null;
            Snow.Hold(420); // снег под островом замирает на время раскрытия — весь кадр отдаём анимации (на весь экран снег не замирает)
            ExpandedView.BeginAnimation(OpacityProperty, new DoubleAnimation(0, 1, dur) { BeginTime = begin, EasingFunction = ease });
            AnimMark("анимации");
            (TabHost.Content as Views.IIslandView)?.OnShown();
            AnimMark("показ вкладки");
        }

        public void Collapse()
        {
            VpnCard.BeginAnimation(OpacityProperty, null); VpnCard.Opacity = 0; VpnCard.Visibility = Visibility.Collapsed;
            if (State == IslandState.Collapsed) return;
            Journal.Info("island", "свернуть (было " + State + ")");
            _leaveClose.Stop();
            if (FocusManager.GetFocusedElement(this) is IInputElement) Keyboard.ClearFocus();
            MakeNoActivate(true);
            State = IslandState.Collapsed;
            SnowBurstSoon(false);
            (_views.TryGetValue("home", out var hv) ? hv as Views.HomeView : null)?.HideCommand();
            // сворачивание как в Apple: остров начинает сжиматься сразу, а содержимое панели одновременно
            // гаснет и чуть уменьшается — никакой тёмной пустой панели между «погасло» и «сжалось»
            int version = ++_collapseVersion;
            MeasureCollapse();
            bool fromPanel = ExpandedView.Visibility == Visibility.Visible;
            _shrinkFromPanel = _shrinking = fromPanel; // углы уменьшаются вместе с высотой (ShrinkRadius), а не скачком
            // свёрнутое содержимое готовим сразу (нужен целевой размер), но показываем только к концу сжатия
            if (fromPanel) { CollapsedView.BeginAnimation(OpacityProperty, null); CollapsedView.Opacity = 0; }
            // Expand() останавливает таймер тоста. Верни текущую плашку загрузки
            // после сворачивания, чтобы пользователь не терял её при выходе из меню.
            if (_currentToast?.Kind == ToastKind.Download)
            {
                var downloadToast = _currentToast;
                _currentToast = null;
                if (!_toasts.Any(t => t.ReplaceKey == downloadToast.ReplaceKey)) _toasts.Enqueue(downloadToast);
            }
            else _currentToast = null; // прежняя плашка не «оживает» в свёрнутой чёлке (громкость, Caps Lock)
            if (_toasts.Count > 0) NextToast();
            else
            {
                ShowCollapsedContent(false);
                ScheduleOledHide(TimeSpan.FromSeconds(1.2));
            }
            // содержимое панели: гаснет и слегка сжимается к верхнему центру, пока остров уменьшается (размер раскладки не меняется)
            var st = new ScaleTransform(1, 1);
            ExpandedView.RenderTransformOrigin = new Point(0.5, 0);
            ExpandedView.RenderTransform = st;
            // панель на время угасания — готовая картинка в видеопамяти: прозрачность и масштаб картинки почти бесплатны,
            // а не перерисовка всех вкладок каждый кадр (из-за этого сворачивание шло ~57 к/с против ~85 у раскрытия)
            if (fromPanel && !_softRender) ExpandedView.CacheMode = new BitmapCache(1) { SnapsToDevicePixels = true };
            if (fromPanel) Snow.Hold(280); // снег замирает, пока панель гаснет и сжимается — кадр отдаём анимации
            var fdur = TimeSpan.FromMilliseconds(150);
            var fease = new CubicEase { EasingMode = EasingMode.EaseInOut };
            st.BeginAnimation(ScaleTransform.ScaleXProperty, new DoubleAnimation(0.94, fdur) { EasingFunction = fease });
            st.BeginAnimation(ScaleTransform.ScaleYProperty, new DoubleAnimation(0.94, fdur) { EasingFunction = fease });
            var fade = new DoubleAnimation(0, fdur) { EasingFunction = fease };
            fade.Completed += (_, __) =>
            {
                if (version != _collapseVersion || State == IslandState.Expanded) return;
                ExpandedView.Visibility = Visibility.Collapsed;
                ExpandedView.Effect = null;
                ExpandedView.CacheMode = null;
            };
            ExpandedView.BeginAnimation(OpacityProperty, fade);
            // свёрнутая чёлка проступает только ближе к концу сжатия
            var show = new DoubleAnimation(0, 1, TimeSpan.FromMilliseconds(160)) { BeginTime = TimeSpan.FromMilliseconds(180), EasingFunction = new CubicEase { EasingMode = EasingMode.EaseOut } };
            show.Completed += (_, __) =>
            {
                if (version != _collapseVersion || State == IslandState.Expanded) return;
                CollapsedView.BeginAnimation(OpacityProperty, null);
                CollapsedView.Opacity = 1;
            };
            if (fromPanel) CollapsedView.BeginAnimation(OpacityProperty, show);
        }

        private readonly Helpers.FrameMeter _collapseMeter = new();
        private DispatcherTimer _collapseMeterStop;

        /// <summary>Замер сворачивания для журнала (само режим отрисовки не переключает — только раскрытие).</summary>
        private void MeasureCollapse()
        {
            _collapseMeter.Start();
            _collapseMeterStop?.Stop();
            _collapseMeterStop = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(650) };
            _collapseMeterStop.Tick += (_, __) =>
            {
                _collapseMeterStop.Stop();
                var (_, _, text) = _collapseMeter.StopStats();
                Journal.Info("render", "сворачивание (" + (_softRender ? "процессор" : "видеокарта") + "): " + text);
            };
            _collapseMeterStop.Start();
        }

        /// <summary>Возвращает остров к состоянию до снимка и восстанавливает обычное автосворачивание.</summary>
        public void RestoreAfterCapture(bool wasExpanded, bool wasActive)
        {
            Visibility = Visibility.Visible;
            _captureRestore.Stop();
            _collapseAfterCaptureRestore = !wasActive;
            if (!wasExpanded)
            {
                if (State == IslandState.Expanded) Collapse();
                return;
            }
            Expand(null);
            _captureRestore.Start();
        }

        private void ShowCollapsedContent(bool onlyIfChanged)
        {
            if (State != IslandState.Collapsed) return;
            CollapsedView.Visibility = Visibility.Visible;
            ToastRow.Visibility = Visibility.Collapsed;
            var m = AppHost.Media?.Current;
            bool timerRunning = AppHost.Timer != null && AppHost.Timer.Running || _benchTimer != null;
            bool timerPaused = AppHost.Timer != null && AppHost.Timer.Paused;
            if (_timerDone) timerRunning = true; // «Готово» держится в чёлке пару секунд
            // своя запись важнее музыки, таймера и загрузки: её кнопки (пауза/стоп, звук, микрофон) должны оставаться в чёлке
            bool ownRec = RegionRecorder.Current != null;
            bool media = !ownRec && AppSettings.Current.MediaEnabled && m != null && m.HasSession && m.IsPlaying && !string.IsNullOrEmpty(m.Title);
            // музыка важнее: таймер тогда показывается маленьким рядом с треком
            bool timer = !ownRec && !media && (timerRunning || timerPaused);
            MediaTimer.Visibility = media && (timerRunning || timerPaused) ? Visibility.Visible : Visibility.Collapsed;
            // загрузка: своя пилюля, а под музыку — маленькая метка «↓ 45%» рядом с треком
            bool dl = !ownRec && _download != null && !media && !timer;
            MediaDownload.Visibility = _download != null && media ? Visibility.Visible : Visibility.Collapsed;

            TimerRow.Visibility = timer ? Visibility.Visible : Visibility.Collapsed;
            MediaRow.Visibility = media ? Visibility.Visible : Visibility.Collapsed;
            DownloadRow.Visibility = dl ? Visibility.Visible : Visibility.Collapsed;
            // игра — вместо часов и погоды нагрузка ПК; музыка, своя запись, таймер и загрузка важнее (запись OBS — красной точкой рядом с нагрузкой)
            bool load = AppSettings.Current.LoadInGames && (AppHost.Watchers?.ShowLoad ?? false) && !ownRec && !media && !timer && !dl;
            LoadRow.Visibility = load ? Visibility.Visible : Visibility.Collapsed;
            IdleRow.Visibility = !timer && !media && !dl && !load ? Visibility.Visible : Visibility.Collapsed;
            SetLoadWanted(load);
            LoadRow.Rec = ObsService.Recording || ObsService.Streaming;
            if (load) LoadRow.Apply(SystemLoad.Latest);
            RevealRow(timer ? TimerRow : media ? MediaRow : dl ? DownloadRow : load ? LoadRow : (UIElement)IdleRow);

            double h = RegionRecorder.Current != null && RecChip.Visibility == Visibility.Visible ? 38 : 34; // своя запись: кнопки крупнее — чёлка чуть выше
            double w = timer ? 240 : (string.IsNullOrEmpty(WeatherMini.Text) ? 176 : 216) + (BatteryMini.Visibility == Visibility.Visible ? 52 : 0) + (RecChip.Visibility == Visibility.Visible ? (RegionRecorder.Current != null ? (RegionRecorder.Current.Paused ? 192 : 158) : 60) : 0);
            if (!AppSettings.Current.ShowClock && !timer && !media) w -= 50;
            else if (AppSettings.Current.ClockSeconds && !timer && !media) w += 24;
            if (media) (w, h) = ApplyPillMode();
            if (MediaTimer.Visibility == Visibility.Visible) w += 60;
            if (MediaDownload.Visibility == Visibility.Visible) w += 54;
            if (load) { w = Helpers.LoadStrip.PillWidth(LoadRow.HasGpu, LoadRow.Rec); h = 34; }
            if (dl) { w = 380; h = 54; } // компактно, как остальные состояния чёлки
            if (Buddy.Visibility == Visibility.Visible && (media || timer)) w += 42; // место для Клоди
            // полоса режима выреза — высотой с настоящую свёрнутую чёлку (с загрузкой и музыкой она выше)
            if (Math.Abs(h - _collapsedH) > 0.5) { _collapsedH = h; Dispatcher.InvokeAsync(Helpers.NotchBar.Update, DispatcherPriority.Background); }
            if (_hoverGrown) { w += 16; h = Math.Max(38, h); }
            // сравниваем с целью анимации, а не с текущим (ещё анимируемым) размером: таймер дёргает это 4 раза в секунду,
            // и раньше «желе» перезапускалось каждые 250 мс — чёлка дрожала, пока шёл таймер
            SetIslandRadius(dl ? 24 : 18); // у пилюли загрузки углы чуть крупнее
            if (onlyIfChanged && Math.Abs(_sizeTarget.Width - w) < 1 && Math.Abs(_sizeTarget.Height - h) < 1) return;
            AnimateSize(w, h, 380);
        }

        private bool _loadWanted;

        /// <summary>Замеры нагрузки идут только пока пилюля нагрузки на экране: ушла в тост, раскрылась или выключена — отписываемся.</summary>
        private void SetLoadWanted(bool on)
        {
            if (on == _loadWanted) return;
            _loadWanted = on;
            if (on) { SystemLoad.Changed += OnLoadChanged; SystemLoad.Start(); }
            else { SystemLoad.Changed -= OnLoadChanged; SystemLoad.Stop(); }
        }

        private void OnLoadChanged(LoadSnapshot s)
        {
            if (State != IslandState.Collapsed || LoadRow.Visibility != Visibility.Visible) { SetLoadWanted(false); return; }
            bool gpuChanged = s.HasGpu != LoadRow.HasGpu;
            LoadRow.Apply(s);
            if (gpuChanged) ShowCollapsedContent(true); // видеокарта появилась/пропала — ширина пилюли другая
        }

        /// <summary>Вид пилюли во время музыки (Настройки → Музыка).</summary>
        private (double w, double h) ApplyPillMode()
        {
            var mode = AppSettings.Current.MusicPill;
            // пилюля «С текстом»: текст текущего трека мог не загрузиться (трек начался раньше) — догружаем
            var cur = AppHost.Media.Current;
            if (mode == "lyrics" && AppHost.Lyrics != null && cur != null && AppHost.Lyrics.Key != cur.Artist + "|" + cur.Title) _ = AppHost.Lyrics.LoadAsync(cur); // один раз на трек, без повторов
            bool hasLyrics = AppSettings.Current.LyricsEnabled && AppHost.Lyrics?.Lines != null && AppHost.Lyrics.Lines.Count > 0;
            MiniButtons.Visibility = mode == "mini" ? Visibility.Visible : Visibility.Collapsed;
            MiniSub.Visibility = mode == "mini" ? Visibility.Visible : Visibility.Collapsed;
            MiniBar.Visibility = mode == "title" || mode == "mini" ? Visibility.Visible : Visibility.Collapsed;
            MiniCenter.Visibility = mode == "bars" ? Visibility.Collapsed : Visibility.Visible;
            MiniCoverBox.Width = MiniCoverBox.Height = mode == "mini" ? 44 : 22;
            MiniCoverBox.CornerRadius = new CornerRadius(mode == "mini" ? 10 : 6);
            UpdateMini();
            return mode switch
            {
                "bars" => (170, 34),
                "mini" => (440, 64),
                "lyrics" => (hasLyrics ? 440 : 340, 42), // выше, чем было: Клоди в шапке, кружась, не задевает край
                _ => (340, 42)
            };
        }

        private void UpdateMiniLive()
        {
            if (MediaRow.Visibility != Visibility.Visible) return;
            var m = AppHost.Media.Current;
            if (MiniBar.Visibility == Visibility.Visible && m.Duration > TimeSpan.Zero)
            {
                // Width двигает раскладку — менять только когда сдвиг виден (≥ 0,25 px), а не каждый кадр на 0,01 px
                double fillW = Math.Max(0, MiniBar.ActualWidth * Math.Clamp(m.LivePosition.TotalSeconds / m.Duration.TotalSeconds, 0, 1));
                if (double.IsNaN(MiniBarFill.Width) || Math.Abs(MiniBarFill.Width - fillW) >= 0.25) MiniBarFill.Width = fillW;
            }
            if (AppSettings.Current.MusicPill == "lyrics")
            {
                // название как запасной текст — строку собираем, только когда сменился трек (не каждый кадр)
                // текст из Spicy Lyrics — до первой строки здесь же и подпись (условие сервиса: рядом с текстом)
                var credit = AppHost.Lyrics?.Credit;
                if (!ReferenceEquals(_pillFallbackFor, m) || !ReferenceEquals(_pillCreditFor, credit))
                {
                    _pillFallbackFor = m;
                    _pillCreditFor = credit;
                    _pillFallback = string.IsNullOrEmpty(m.Artist) ? m.Title : m.Title + " — " + m.Artist;
                    if (credit != null)
                        _pillFallback += " · Spicy Lyrics" + (credit.Provider != "Spicy Lyrics" ? " · " + credit.Provider : "")
                            + (credit.Uploader != null ? " · " + credit.Uploader.Name : "") + (credit.Maker != null ? " · " + credit.Maker.Name : "");
                }
                MiniLyric.Render(AppHost.Lyrics?.Lines, m.LivePosition, _pillFallback, _frameDt);
            }
            MiniPlayIcon.Kind = m.IsPlaying ? "Pause" : "Play";
        }

        private Services.MediaInfo _pillFallbackFor;
        private Services.SpicyLyrics.Credit _pillCreditFor;
        private string _pillFallback;

        private void OnMiniPrev(object s, RoutedEventArgs e) => AppHost.Media.Previous();
        private void OnMiniNext(object s, RoutedEventArgs e) => AppHost.Media.Next();
        private void OnMiniPlay(object s, RoutedEventArgs e) => AppHost.Media.PlayPause();

        private void UpdateMini()
        {
            var m = AppHost.Media.Current;
            var mode = AppSettings.Current.MusicPill;
            // «С текстом» — своя строка в стиле Spotify; в остальных видах обычное название
            bool lyr = mode == "lyrics";
            MiniTitle.Visibility = lyr ? Visibility.Collapsed : Visibility.Visible;
            MiniLyric.Visibility = lyr ? Visibility.Visible : Visibility.Collapsed;
            if (!lyr) MiniLyric.Reset();
            if (mode == "mini") { MiniTitle.Text = m.Title; MiniSub.Text = m.Artist; }
            else if (mode != "lyrics") MiniTitle.Text = string.IsNullOrEmpty(m.Artist) ? m.Title : m.Title + " — " + m.Artist;
            MiniCover.Source = m.Cover;
            // название может обрезаться — полный текст в подсказке
            MiniTitle.ToolTip = string.IsNullOrEmpty(m.Artist) ? m.Title : m.Title + " — " + m.Artist;
        }

        private int _collapseVersion;
        private int _slideDir = 1;
        private UIElement _lastRow;

        private Size _sizeTarget = new(210, 34);

        // ----- Своя пружина размера пилюли: шагается в общем кадре (FrameClock), а не WPF-анимацией -----
        // Отдельная пружина на ширину и на высоту. Затухание подбирается под желаемый перелёт в пикселях,
        // поэтому и на маленькой смене пилюли, и на раскрытии панели перелёт «в меру», а не резиновый.
        private double _spW = 210, _spH = 34, _spVW, _spVH;   // текущие размеры и скорости
        private double _spTW = 210, _spTH = 34;                // цель
        private double _spK = 420, _spM = 0.9, _spCW, _spCH;   // жёсткость, масса, затухание по осям
        private bool _spActive, _spInit;

        /// <summary>Затухание под перелёт: overshoot = min(0,113; P/|Δ|), r = −ln(o)/π, ζ = r/√(1+r²), c = 2√(k·m)·ζ.</summary>
        private static double SpringDamping(double stiffness, double mass, double overshootPx, double delta)
        {
            double o = Math.Min(0.113, overshootPx / Math.Max(Math.Abs(delta), 1));
            double r = -Math.Log(o) / Math.PI;
            double zeta = r / Math.Sqrt(1 + r * r);
            return 2 * Math.Sqrt(stiffness * mass) * zeta;
        }

        private double SnapPx(double v)
        {
            double dpi = VisualTreeHelper.GetDpi(this).DpiScaleX; // к физическим пикселям — край не дрожит
            return Math.Round(v * dpi) / dpi;
        }

        private void AnimateSize(double w, double h, int ms, bool spring = false)
        {
            _sizeTarget = new Size(w, h);
            FitWindowGrow(Math.Max(w, _spInit ? _spW : 0), Math.Max(h, _spInit ? _spH : 0)); // запаса не хватает — окно растёт ступенькой до пружины
            if (!_spInit)
            {
                _spInit = true;
                _spW = Island.ActualWidth > 0 ? Island.ActualWidth : (double.IsNaN(Island.Width) ? w : Island.Width);
                _spH = Island.ActualHeight > 0 ? Island.ActualHeight : (double.IsNaN(Island.Height) ? h : Island.Height);
            }
            // раскрытие — мягкая пружина с заметным перелётом, сворачивание — жёстче и с меньшим, мелкие смены пилюли — почти без перелёта
            double k = 460, m = 0.85, pw = 4, ph = 2;
            // раскрытие и сворачивание ускорены ~в 1,35 раза (жёсткость ×1,8), перелёт в точках тот же
            if (spring) { k = 760; m = 0.9; pw = 16; ph = 7; }
            if (_shrinkFromPanel)
            {
                // панель сворачивается в чёлку; радиус углов ведёт ShrinkRadius, пока высота идёт к чёлке
                _shrinkFromPanel = false;
                _shrinking = true;
                k = 950; m = 0.8; pw = 8; ph = 4;
            }
            // Мягкая тень (размытие r=28) пересчитывается каждый кадр, пока размер острова меняется, — на время большой анимации
            // (раскрытие/сворачивание панели) снимаем размытие, после неё возвращаем. Мелкие смены пилюли дёшевы — тень оставляем.
            bool big = Math.Max(h, Island.ActualHeight) > 120;
            if (big && IslandShadow.Effect != null) { _shadowEffect ??= IslandShadow.Effect; IslandShadow.Effect = null; }
            _spK = k; _spM = m;
            _spTW = w; _spTH = h;
            // прервали прошлую пружину — скорости остаются, новая цель подхватывается без рывка
            _spCW = SpringDamping(k, m, pw, w - _spW);
            _spCH = SpringDamping(k, m, ph, h - _spH);
            _spActive = true;
            _spFrames = 0;
        }
        private int _spFrames;   // кадров с начала текущей анимации размера

        /// <summary>Шаг пружин размера (полунеявный Эйлер с подшагами ≤ 1/240 с). Вызывается из общего кадра.</summary>
        private bool _spLandArm;   // идёт сворачивание в чёлку — ждём момента посадки
        private void StepIslandSpring(double dt)
        {
            if (!_spActive) return;
            Isle.Helpers.FrameClock.MarkActive();          // пока остров меняет размер — остальные слои рисуют каждый кадр
            dt = Math.Min(dt, 0.05);          // после подвисания не «выстреливать» пружиной
            // первые кадры анимации после простоя бывают долгими (окно растёт, видеокарта «просыпается»):
            // не даём пружине перепрыгнуть кусок пути — начало чуть растягивается во времени, зато без рывка
            if (_spFrames++ < 4) dt = Math.Min(dt, 1 / 60.0);
            int n = Math.Max(1, (int)Math.Ceiling(dt * 240));
            double h = dt / n;
            for (int i = 0; i < n; i++)
            {
                _spVW += (-_spK * (_spW - _spTW) - _spCW * _spVW) / _spM * h; _spW += _spVW * h;
                _spVH += (-_spK * (_spH - _spTH) - _spCH * _spVH) / _spM * h; _spH += _spVH * h;
            }
            bool done = Math.Abs(_spW - _spTW) < 0.2 && Math.Abs(_spVW) < 2 && Math.Abs(_spH - _spTH) < 0.2 && Math.Abs(_spVH) < 2;
            if (done) { _spW = _spTW; _spH = _spTH; _spVW = _spVH = 0; _spActive = false; ScheduleFitShrink(); }
            double w = SnapPx(Math.Max(1, _spW)), hh = SnapPx(Math.Max(1, _spH));
            if (Island.Width != w) Island.Width = w;
            if (Island.Height != hh) Island.Height = hh;
            // посадка в чёлку: высота пересекла цель сверху вниз на скорости — всплеск жидкого края ровно в этот момент
            bool above = _spH > _spTH + 0.5;
            if (_spLandArm && !above) { Edge.Splash(_spVH); _spLandArm = false; }
            else if (above && _spTH < 70 && _spVH < -200) _spLandArm = true;
            Edge.NotifyHeight(hh, dt); // резкая смена высоты «встряхивает» жидкий край
            if (done)
            {
                if (!_softRender && _shadowEffect != null && IslandShadow.Effect == null) IslandShadow.Effect = _shadowEffect;
                ShrinkRadius(hh);
                if (!_shrinking) SetIslandRadius(State == IslandState.Expanded ? 40 : _pillRadius, true);
            }
            else if (!_shrinking) SetIslandRadius(Math.Min(State == IslandState.Expanded ? 40 : _pillRadius, hh / 2), true); // углы не больше половины высоты
        }

        private bool _shrinkFromPanel, _shrinking;
        private double _pillRadius = 18;

        /// <summary>Пока панель сжимается в чёлку, углы плавно уменьшаются 40 → 18 вместе с высотой (а не скачком в начале).</summary>
        private void ShrinkRadius(double h = -1)
        {
            if (!_shrinking) return;
            if (State == IslandState.Expanded) { _shrinking = false; return; }
            if (h < 0) h = Island.Height;
            double h0 = _sizeTarget.Height;
            double k = Math.Clamp((h - h0) / Math.Max(1, ExpandedSize.Height - h0), 0, 1);
            if (k <= 0.001) _shrinking = false;
            SetIslandRadius(Math.Min(_pillRadius + (40 - _pillRadius) * k, Math.Max(1, h / 2)), true);
        }

        private void SetIslandRadius(double r) => SetIslandRadius(r, false);

        private void SetIslandRadius(double r, bool shrink)
        {
            if (!shrink) _pillRadius = r;
            if (_shrinking && !shrink) return; // радиус ведёт сжатие, к концу придёт ровно к _pillRadius
            if (Math.Abs(Island.CornerRadius.BottomLeft - r) < 0.5) return;
            Island.CornerRadius = new CornerRadius(0, 0, r, r);
            DropHint.CornerRadius = IslandShadow.CornerRadius = Island.CornerRadius;
            Edge.CornerRadius = r;
            UpdateClip();
        }

        /// <summary>Новое состояние свёрнутой чёлки проявляется и чуть съезжает на место.</summary>
        private void RevealRow(UIElement row)
        {
            if (row == null || ReferenceEquals(row, _lastRow)) return;
            _lastRow = row;
            // строка свёрнутой чёлки (музыка, таймер, загрузка, уведомление) появляется снизу с лёгкой пружинкой
            var tt = new TranslateTransform(0, 6);
            var sc = new ScaleTransform(0.94, 0.94);
            var group = new TransformGroup();
            group.Children.Add(sc); group.Children.Add(tt);
            row.RenderTransform = group;
            if (row is FrameworkElement fe) fe.RenderTransformOrigin = new Point(0.5, 0.5);
            var ease = new CubicEase { EasingMode = EasingMode.EaseOut };
            var spring = new BackEase { Amplitude = 0.35, EasingMode = EasingMode.EaseOut };
            tt.BeginAnimation(TranslateTransform.YProperty, new DoubleAnimation(0, TimeSpan.FromMilliseconds(300)) { EasingFunction = ease });
            sc.BeginAnimation(ScaleTransform.ScaleXProperty, new DoubleAnimation(1, TimeSpan.FromMilliseconds(380)) { EasingFunction = spring });
            sc.BeginAnimation(ScaleTransform.ScaleYProperty, new DoubleAnimation(1, TimeSpan.FromMilliseconds(380)) { EasingFunction = spring });
            row.BeginAnimation(OpacityProperty, new DoubleAnimation(0, 1, TimeSpan.FromMilliseconds(260)) { BeginTime = TimeSpan.FromMilliseconds(50) });
        }

        private static void Fade(UIElement el, double to, int ms, int delayMs = 0)
        {
            el.BeginAnimation(OpacityProperty, new DoubleAnimation(to, TimeSpan.FromMilliseconds(ms)) { BeginTime = TimeSpan.FromMilliseconds(delayMs) });
        }

        // ===================== Вкладки =====================

        private void OnTab(object sender, RoutedEventArgs e)
        {
            if (!_ready) return;
            if (sender == TabHome) SelectTab("home");
            else if (sender == TabClip) SelectTab("clip");
            else if (sender == TabShelf) SelectTab("shelf");
            else if (sender == TabPhone) SelectTab("phone");
            else if (sender == TabText) SelectTab("text");
            else if (sender == TabChat) SelectTab("chat");
            else if (sender == TabNotes) SelectTab("notes");
            else if (sender == TabCalendar) SelectTab("calendar");
            else if (sender == TabWeather) SelectTab("weather");
            else if (sender == TabControls) SelectTab("controls");
        }

        public FrameworkElement GetView(string tab)
        {
            if (_views.TryGetValue(tab, out var v)) return v;
            v = tab switch
            {
                "clip" => new Views.ClipboardView(),
                "shelf" => new Views.ShelfView(),
                "phone" => new Views.PhoneView(),
                "text" => new Views.TextView(),
                "chat" => new Views.ChatView(),
                "notes" => new Views.NotesView(),
                "calendar" => new Views.CalendarView(),
                "weather" => new Views.WeatherView(),
                "controls" => new Views.ControlsView(),
                _ => new Views.HomeView()
            };
            _views[tab] = v;
            return v;
        }

        /// <summary>Видимые вкладки в порядке из настроек (Настройки → Внешний вид → Вкладки).</summary>
        private static string[] TabOrder => Helpers.IslandTabs.Visible().ToArray();

        /// <summary>Расставить вкладки по настройкам: порядок и какие спрятаны. Вызывается и из Настроек — сразу видно в чёлке.</summary>
        public void ApplyTabs()
        {
            var order = Helpers.IslandTabs.Order();
            var buttons = order.Select(TabButton).ToList();
            TabBar.Children.Clear();
            foreach (var (id, rb) in order.Zip(buttons))
            {
                rb.Visibility = Helpers.IslandTabs.IsHidden(id) ? Visibility.Collapsed : Visibility.Visible;
                TabBar.Children.Add(rb);
            }
            Journal.Info("island", "вкладки: " + string.Join(", ", Helpers.IslandTabs.Visible()));
            if (Helpers.IslandTabs.IsHidden(_currentTab)) SelectTab("home");
            else MoveTabIndicator(TabButton(_currentTab), false);
        }

        /// <summary>Подсветка плавно переезжает под выбранную вкладку и подстраивается по ширине.</summary>
        private void MoveTabIndicator(RadioButton rb, bool animate)
        {
            Dispatcher.InvokeAsync(() =>
            {
                try
                {
                    // вкладка спрятана в настройках, но её открыли горячей клавишей — подсветку не показываем
                    TabIndicator.Opacity = rb.Visibility == Visibility.Visible ? 1 : 0;
                    if (rb.Visibility != Visibility.Visible) return;
                    var x = rb.TranslatePoint(new Point(0, 0), TabBar).X;
                    double w = rb.ActualWidth - 2; // у вкладок справа отступ 2
                    var dur = TimeSpan.FromMilliseconds(animate ? 380 : 0);
                    var ease = new Helpers.Spring { Damping = 9, Frequency = 9 };
                    TabIndicatorT.BeginAnimation(TranslateTransform.XProperty, new DoubleAnimation(x, dur) { EasingFunction = ease });
                    TabIndicator.BeginAnimation(WidthProperty, new DoubleAnimation(Math.Max(30, w), dur) { EasingFunction = ease });
                    // подпись выбранной вкладки раскрывается чуть позже — когда её ширина изменится, подсветка догонит
                    // (раньше в «Закате» иногда оставался кружок шириной с иконку)
                    SizeChangedEventHandler follow = null;
                    follow = (_, __) =>
                    {
                        if (rb.IsChecked != true) { rb.SizeChanged -= follow; return; }
                        var x2 = rb.TranslatePoint(new Point(0, 0), TabBar).X;
                        TabIndicatorT.BeginAnimation(TranslateTransform.XProperty, new DoubleAnimation(x2, TimeSpan.FromMilliseconds(200)) { EasingFunction = ease });
                        TabIndicator.BeginAnimation(WidthProperty, new DoubleAnimation(Math.Max(30, rb.ActualWidth - 2), TimeSpan.FromMilliseconds(200)) { EasingFunction = ease });
                    };
                    rb.SizeChanged += follow;
                    var stop = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(900) };
                    stop.Tick += (_, __) => { stop.Stop(); rb.SizeChanged -= follow; };
                    stop.Start();
                }
                catch { }
            }, DispatcherPriority.Loaded);
        }

        private RadioButton TabButton(string tab) => tab switch
        {
            "clip" => TabClip, "shelf" => TabShelf, "phone" => TabPhone, "text" => TabText, "chat" => TabChat, "notes" => TabNotes, "calendar" => TabCalendar,
            "weather" => TabWeather, "controls" => TabControls, _ => TabHome
        };

        public void SelectTab(string tab)
        {
            Journal.Info("island", "вкладка " + tab);
            int from = Array.IndexOf(TabOrder, _currentTab), to = Array.IndexOf(TabOrder, tab);
            _slideDir = to >= from ? 1 : -1;
            _currentTab = tab;
            if (_ready && AppSettings.Current.LastTab != tab) { AppSettings.Current.LastTab = tab; AppSettings.Current.SaveSoon(); }
            var rb = TabButton(tab);
            if (rb.IsChecked != true) rb.IsChecked = true; // вызовет OnTab ещё раз — это безопасно
            MoveTabIndicator(rb, State == IslandState.Expanded);
            var view = GetView(tab);
            if (!ReferenceEquals(TabHost.Content, view))
            {
                TabHost.Content = view;
                view.Opacity = 0;
                view.BeginAnimation(OpacityProperty, new DoubleAnimation(0, 1, TimeSpan.FromMilliseconds(240)) { EasingFunction = new CubicEase { EasingMode = EasingMode.EaseOut } });
                // вкладка чуть «подрастает» на место — мягче, чем просто сдвиг
                if (view.RenderTransform is not ScaleTransform vs) { view.RenderTransform = vs = new ScaleTransform(1, 1); view.RenderTransformOrigin = new Point(0.5, 0.35); }
                var grow = new DoubleAnimation(0.975, 1, TimeSpan.FromMilliseconds(340)) { EasingFunction = new QuinticEase { EasingMode = EasingMode.EaseOut } };
                vs.BeginAnimation(ScaleTransform.ScaleXProperty, grow);
                vs.BeginAnimation(ScaleTransform.ScaleYProperty, grow);
                // содержимое въезжает со стороны выбранной вкладки
                var ease = new CubicEase { EasingMode = EasingMode.EaseOut };
                TabSlide.BeginAnimation(TranslateTransform.XProperty, new DoubleAnimation(26 * _slideDir, 0, TimeSpan.FromMilliseconds(300)) { EasingFunction = ease });
                TabSlide.BeginAnimation(TranslateTransform.YProperty, null);
                if (State == IslandState.Expanded) (view as Views.IIslandView)?.OnShown();
            }
        }

        private void OnPin(object sender, RoutedEventArgs e) => _pinned = PinChip.IsChecked == true;

        private Views.SettingsWindow _settings;

        public void OpenSettings(string section = null)
        {
            Collapse();
            if (_settings == null || !_settings.IsLoaded)
            {
                _settings = new Views.SettingsWindow();
                _settings.Closed += (_, __) => _settings = null;
                _settings.Show();
            }
            if (section != null) _settings.ShowSection(section);
            if (_settings.WindowState == WindowState.Minimized) _settings.WindowState = WindowState.Normal;
            _settings.Activate();
            Win32.ForceForeground(new WindowInteropHelper(_settings).Handle);
        }

        private void OnSettingsClick(object sender, RoutedEventArgs e) { SettingsBtn.IsChecked = false; OpenSettings(); } // кнопка, а не переключатель

        // ===================== Голосовая команда ИИ (Ctrl+Alt+A) =====================

        private readonly DispatcherTimer _voiceKeyPoll = new() { Interval = TimeSpan.FromMilliseconds(50) };
        private DateTime _voiceKeyDown;

        /// <summary>
        /// Зажал Ctrl+Alt+A — слушаем, отпустил — ИИ выполняет сказанное.
        /// Если просто коротко нажать — запись идёт до следующего нажатия.
        /// </summary>
        private void VoiceCommandKey()
        {
            if (AppHost.Voice.Recording)
            {
                // второе нажатие в режиме «нажал-нажал»
                _voiceKeyPoll.Stop();
                _ = AppHost.Voice.StopAsync(t => _ = RunVoiceCommand(t), command: true);
                return;
            }
            AppHost.Voice.Start("Говори команду и отпусти клавиши · например: «открой телеграм» или «сделай текст официальнее»");
            if (!AppHost.Voice.Recording) return;
            _voiceKeyDown = DateTime.Now;
            if (_voiceKeyPoll.Tag == null)
            {
                _voiceKeyPoll.Tag = true;
                _voiceKeyPoll.Tick += (_, __) =>
                {
                    if (!AppHost.Voice.Recording) { _voiceKeyPoll.Stop(); return; }
                    // основная клавиша сочетания (по умолчанию A) ещё зажата — сочетание можно переназначить
                    uint vk = TryParseHotkey(AppSettings.Current.HotkeyVoiceCommand, out uint vkMods, out uint k) ? k : 0x41;
                    bool held = (Win32.GetAsyncKeyState((int)vk) & 0x8000) != 0;
                    if (held) return;
                    _voiceKeyPoll.Stop();
                    if (DateTime.Now - _voiceKeyDown < TimeSpan.FromMilliseconds(400)) return; // короткое нажатие — запись идёт до второго нажатия
                    _ = AppHost.Voice.StopAsync(t => _ = RunVoiceCommand(t), command: true);
                };
            }
            _voiceKeyPoll.Start();
        }

        /// <summary>Последние голосовые команды и ответы: ИИ помнит их 5 минут («а теперь на 10 минут», «повтори»).</summary>
        private readonly List<(DateTime at, ChatMessage msg)> _voiceContext = new();

        private async Task RunVoiceCommand(string text)
        {
            if (string.IsNullOrWhiteSpace(text)) return;
            // «сделай этот текст официальнее», «исправь ошибки в сообщении» — правим текст в поле ввода, где стоит курсор
            if (TextEditor.IsEditRequest(text)) { await TextEditor.EditFocusedAsync(text); return; }
            ToastBus.Show(new Toast { Title = "«" + text + "»", Subtitle = "Думаю…", Icon = Icons.Chat, ReplaceKey = "voice", Important = true, Duration = TimeSpan.FromSeconds(30) });
            _voiceContext.RemoveAll(c => DateTime.Now - c.at > TimeSpan.FromMinutes(5));
            var history = _voiceContext.Select(c => c.msg).ToList();
            history.Add(new() { Role = "user", Text = text + "\n\n(Это голосовая команда: если просят что-то сделать — выполни командой, ответ дай одной короткой фразой. " +
                "Если просят переписать, исправить, перевести, сократить или оформить текст, который пользователь набрал или выделил, — " +
                "ты его не видишь, Isle сам возьмёт его из поля ввода: НЕ проси прислать текст, ответь только строкой [[edit: что сделать с текстом]].)" });
            string answer;
            try { answer = await AiService.AskAsync(Views.ChatView.BuildHistory(history)); }
            catch (Exception ex) { answer = "Ошибка: " + ex.Message; }
            bool ok = !(answer ?? "").StartsWith("Ошибка") && !(answer ?? "").StartsWith("Нужен API-ключ");
            if (ok)
            {
                _voiceContext.Add((DateTime.Now, new ChatMessage { Role = "user", Text = text }));
                _voiceContext.Add((DateTime.Now, new ChatMessage { Role = "assistant", Text = answer }));
                if (_voiceContext.Count > 12) _voiceContext.RemoveRange(0, _voiceContext.Count - 12);
            }
            var (clean, actions) = AiActions.Extract(answer ?? "");
            // ИИ понял, что это правка набранного текста — берём текст из поля, переписываем и вставляем на место
            var edit = actions.FirstOrDefault(a => a.Name == "edit");
            if (edit != null)
            {
                await TextEditor.EditFocusedAsync(string.IsNullOrWhiteSpace(edit.Arg) ? text : edit.Arg);
                return;
            }
            var reports = new List<string>();
            var confirm = new List<AiAction>();
            foreach (var a in actions)
            {
                if (a.NeedsConfirm) confirm.Add(a);
                else reports.Add(AiActions.Run(a));
            }
            bool failed = (answer ?? "").StartsWith("Ошибка") || (answer ?? "").StartsWith("Нужен API-ключ") || reports.Any(r => r.StartsWith("✗"));
            var sub = reports.Count > 0 ? string.Join(" · ", reports) : clean;
            if (sub.Length > 160) sub = sub.Substring(0, 160) + "…";
            ToastBus.Show(new Toast
            {
                Kind = failed ? ToastKind.Error : ToastKind.Success,
                Title = reports.Count > 0 && clean.Length > 0 && clean.Length <= 80 ? clean : "«" + text + "»",
                Subtitle = sub, Icon = failed ? Icons.Info : Icons.Check, ReplaceKey = "voice", Important = true,
                Duration = TimeSpan.FromSeconds(Math.Clamp(2 + sub.Length / 25.0, 3, 9))
            });
            if (confirm.Count > 0)
            {
                // опасное (консоль, сон, блокировка) — только по кнопке: открываем чат с подтверждением
                Expand("chat");
                (GetView("chat") as Views.ChatView)?.AddExchange(text, clean, confirm);
            }
        }

        private async void OnLangClick(object sender, RoutedEventArgs e)
        {
            // Куда переключаем: окно, где ты печатаешь. Если сейчас активен остров, рабочий стол или обои —
            // берём последнее обычное окно (раньше раскладка менялась у самой чёлки или рабочего стола — и «ничего не происходило»).
            var fg = Win32.GetForegroundWindow();
            bool fgReal = fg != IntPtr.Zero && fg != _hwnd && !IsDesktopWindow(fg);
            var target = fgReal ? fg : AppHost.Watchers.LastRealWindow;
            if (target == IntPtr.Zero || !Win32.IsWindow(target)) target = fgReal ? fg : PreviousForeground;
            if (target == IntPtr.Zero || !Win32.IsWindow(target)) target = fg;

            var before = (int)((long)Win32.LayoutOf(Win32.FocusWindowOf(target)) & 0xFFFF);
            bool changed = false, activated = false, pressed = false;
            // 1) Окно, где ты печатаешь, делаем активным. Если просить раскладку у неактивного окна, Windows
            //    при его следующей активации возвращает прежнюю — смена «срабатывала» и тут же пропадала.
            if (target != IntPtr.Zero && target != fg && Win32.IsWindow(target))
            {
                activated = Win32.SetForegroundWindow(target);
                for (int i = 0; i < 6 && Win32.GetForegroundWindow() != target; i++) await Task.Delay(25);
                fg = Win32.GetForegroundWindow();
            }
            // 2) Просим систему включить следующую раскладку (WM_INPUTLANGCHANGEREQUEST — то же, что делает
            //    панель задач): полю с фокусом, самому окну и его IME-окну. Клавиши не нажимаем.
            var nextHkl = Win32.RequestNextLayout(target);
            for (int i = 0; i < 10 && (int)((long)Win32.LayoutOf(Win32.FocusWindowOf(target)) & 0xFFFF) == before; i++) await Task.Delay(30);
            changed = (int)((long)Win32.LayoutOf(Win32.FocusWindowOf(target)) & 0xFFFF) != before;
            // 3) Окно просьбу проигнорировало (консоль, некоторые игры) — тогда, и только тогда, сочетание пользователя
            if (!changed && fg == target && Win32.LayoutHotkeyEnabled())
            {
                await WaitModifiersUp();
                pressed = Win32.PressLayoutHotkey();
                Win32.ReleaseModifiers();
                for (int i = 0; pressed && i < 8 && (int)((long)Win32.LayoutOf(Win32.FocusWindowOf(target)) & 0xFFFF) == before; i++) await Task.Delay(50);
                changed = (int)((long)Win32.LayoutOf(Win32.FocusWindowOf(target)) & 0xFFFF) != before;
            }
            var next = (int)((long)nextHkl & 0xFFFF);
            Journal.Info("layout", "кнопка раскладки: окно «" + WindowClass(target) + "»" + (activated ? ", сделано активным" : "")
                + (fg == target ? "" : ", окно НЕ активно") + (nextHkl != IntPtr.Zero ? ", запрос отправлен" : "") + (pressed ? ", запрос не сработал — нажато сочетание" : ""));
            int now = (int)((long)Win32.LayoutOf(Win32.FocusWindowOf(target)) & 0xFFFF);
            int shown = changed ? now : next;
            Journal.Info("layout", "кнопка раскладки: итог — " + (changed ? "переключилась на " + Services.SystemWatchers.LangCode(now) : "окно не подтвердило смену"));
            if (shown != 0 && shown != before)
            {
                AppHost.Watchers.ForceLanguage(shown);
                // своя всплывашка: в раскрытой панели обычные не показываются, а тут ты сам нажал — нужна отдача
                ToastBus.Show(new Toast
                {
                    Kind = ToastKind.Layout, Title = Services.SystemWatchers.LangName(shown), Badge = AppHost.Watchers.LanguageCode,
                    Icon = Icons.Keyboard, ReplaceKey = "layout", Important = true, Duration = TimeSpan.FromSeconds(1.2)
                });
            }
            else
                ToastBus.Show(new Toast
                {
                    Kind = ToastKind.Error, Title = "Раскладка не переключилась", Icon = Icons.Keyboard, ReplaceKey = "layout", Important = true, Duration = TimeSpan.FromSeconds(5),
                    Subtitle = "Включи Alt+Shift: Параметры → Время и язык → Ввод → Дополнительные параметры клавиатуры → Сочетания клавиш"
                });
        }

        private static string WindowClass(IntPtr h)
        {
            try { var sb = new System.Text.StringBuilder(64); Win32.GetClassName(h, sb, sb.Capacity); return sb.ToString(); } catch { return "?"; }
        }

        /// <summary>Значок раскладки в панели: короткий «переворот», чтобы смена была заметна.</summary>
        private void AnimateLangChip()
        {
            if (LangChip.RenderTransform is not ScaleTransform sc)
            {
                sc = new ScaleTransform(1, 1);
                LangChip.RenderTransform = sc;
                LangChip.RenderTransformOrigin = new Point(0.5, 0.5);
            }
            var flip = new DoubleAnimationUsingKeyFrames { Duration = TimeSpan.FromMilliseconds(320) };
            flip.KeyFrames.Add(new EasingDoubleKeyFrame(0.2, KeyTime.FromTimeSpan(TimeSpan.Zero)));
            flip.KeyFrames.Add(new EasingDoubleKeyFrame(1, KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(320)), new BackEase { Amplitude = 0.5, EasingMode = EasingMode.EaseOut }));
            sc.BeginAnimation(ScaleTransform.ScaleYProperty, flip);
            LangChip.BeginAnimation(OpacityProperty, new DoubleAnimation(0.3, 1, TimeSpan.FromMilliseconds(260)));
        }

        private static async Task WaitModifiersUp()
        {
            for (int i = 0; i < 20; i++)
            {
                bool down = false;
                foreach (int vk in new[] { 0x10, 0x11, 0x12, 0x5B, 0x5C }) down |= (Win32.GetAsyncKeyState(vk) & 0x8000) != 0;
                if (!down) return;
                await Task.Delay(50);
            }
        }

        private static bool IsDesktopWindow(IntPtr h)
        {
            var sb = new System.Text.StringBuilder(64);
            Win32.GetClassName(h, sb, sb.Capacity);
            var c = sb.ToString();
            return c is "Progman" or "WorkerW" or "Shell_TrayWnd" or "Shell_SecondaryTrayWnd";
        }

        private async void OnVpnClick(object sender, RoutedEventArgs e)
        {
            if (Keyboard.Modifiers.HasFlag(ModifierKeys.Shift))
            {
                VpnText.Text = "…";
                var msg = await AppHost.Vpn.DisconnectAsync();
                ToastBus.Show(new Toast { Title = msg, Icon = Icons.Shield, Important = true, Duration = TimeSpan.FromSeconds(3) });
                return;
            }
            Collapse();
            var err = AppHost.Vpn.OpenClient();
            if (err != null) ToastBus.Show(new Toast { Title = err, Icon = Icons.Shield, Important = true, Duration = TimeSpan.FromSeconds(3) });
        }

        private DispatcherTimer _vpnHover;

        private void FillVpnCard()
        {
            var v = AppHost.Vpn;
            VpnCardTitle.Text = v.Active ? "VPN подключён" : "VPN выключен";
            VpnCardName.Text = string.IsNullOrEmpty(v.Name) ? "сетевой адаптер не определён" : v.Name;
            VpnCardCountry.Text = !string.IsNullOrEmpty(v.CountryName) ? v.CountryName + (string.IsNullOrEmpty(v.Country) ? "" : " · " + v.Country) : "определяю…";
            VpnCardIp.Text = string.IsNullOrEmpty(v.Ip) ? "—" : v.Ip;
        }

        /// <summary>Наведение на значок VPN: карточка с подробностями появляется под ним, внутри чёлки.</summary>
        private void OnVpnEnter(object sender, MouseEventArgs e)
        {
            _vpnHover?.Stop();
            _vpnHover = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(220) };
            _vpnHover.Tick += (_, __) =>
            {
                _vpnHover.Stop();
                if (!VpnChip.IsMouseOver || State != IslandState.Expanded) return;
                FillVpnCard();
                var host = (FrameworkElement)VpnCard.Parent;
                VpnCard.Visibility = Visibility.Visible;
                VpnCard.UpdateLayout();
                var p = VpnChip.TranslatePoint(new Point(VpnChip.ActualWidth, VpnChip.ActualHeight), host);
                // правым краем — к правому краю значка, но не за край острова
                double left = Math.Max(8, Math.Min(p.X - VpnCard.ActualWidth, host.ActualWidth - VpnCard.ActualWidth - 8));
                VpnCard.Margin = new Thickness(left, p.Y + 8, 0, 0);
                var ease = new System.Windows.Media.Animation.CubicEase { EasingMode = System.Windows.Media.Animation.EasingMode.EaseOut };
                VpnCard.BeginAnimation(OpacityProperty, new System.Windows.Media.Animation.DoubleAnimation(1, TimeSpan.FromMilliseconds(160)));
                VpnCardT.BeginAnimation(TranslateTransform.YProperty, new System.Windows.Media.Animation.DoubleAnimation(-6, 0, TimeSpan.FromMilliseconds(200)) { EasingFunction = ease });
            };
            _vpnHover.Start();
        }

        private void OnVpnLeave(object sender, MouseEventArgs e)
        {
            _vpnHover?.Stop();
            HideVpnCard();
        }

        private void HideVpnCard()
        {
            if (VpnCard.Visibility != Visibility.Visible) return;
            var a = new System.Windows.Media.Animation.DoubleAnimation(0, TimeSpan.FromMilliseconds(120));
            a.Completed += (_, __) => { if (VpnCard.Opacity < 0.01) VpnCard.Visibility = Visibility.Collapsed; };
            VpnCard.BeginAnimation(OpacityProperty, a);
        }

        private void OnVpnRightClick(object sender, MouseButtonEventArgs e)
        {
            AppHost.Vpn.Recheck();
            e.Handled = true;
        }

        /// <summary>Обрезка по настоящей форме острова (скруглённые нижние углы).</summary>
        private void UpdateClip()
        {
            double w = Island.ActualWidth, h = Island.ActualHeight, r = Math.Min(Island.CornerRadius.BottomLeft, Math.Min(w, h) / 2);
            if (w <= 0 || h <= 0) return;
            var g = new StreamGeometry();
            using (var c = g.Open())
            {
                c.BeginFigure(new Point(0, 0), true, true);
                c.LineTo(new Point(w, 0), false, false);
                c.LineTo(new Point(w, h - r), false, false);
                c.ArcTo(new Point(w - r, h), new Size(r, r), 0, false, SweepDirection.Clockwise, false, false);
                c.LineTo(new Point(r, h), false, false);
                c.ArcTo(new Point(0, h - r), new Size(r, r), 0, false, SweepDirection.Clockwise, false, false);
            }
            g.Freeze();
            Island.Clip = g;

            // контур по краю — на полпикселя внутрь, чтобы линия не резалась обрезкой и шла гладко
            const double i = 0.5;
            var o = new StreamGeometry();
            using (var c = o.Open())
            {
                c.BeginFigure(new Point(i, 0), false, false);
                c.LineTo(new Point(i, h - r), true, true);
                c.ArcTo(new Point(r, h - i), new Size(Math.Max(0, r - i), Math.Max(0, r - i)), 0, false, SweepDirection.Counterclockwise, true, true);
                c.LineTo(new Point(w - r, h - i), true, true);
                c.ArcTo(new Point(w - i, h - r), new Size(Math.Max(0, r - i), Math.Max(0, r - i)), 0, false, SweepDirection.Counterclockwise, true, true);
                c.LineTo(new Point(w - i, 0), true, true);
            }
            o.Freeze();
            IslandOutline.Data = o;
        }

        /// <summary>Настройки музыки поменялись — перестроить пилюлю и плеер.</summary>
        public void ApplyMusicSettings()
        {
            if (_views.TryGetValue("home", out var hv)) (hv as Views.HomeView)?.ApplyPlayerStyle();
            Clock();
            if (State == IslandState.Collapsed) ShowCollapsedContent(false);
        }

        /// <summary>Акцент, прозрачность и персонаж из настроек.</summary>
        /// <summary>Снег из-под чёлки: зимой (1 декабря — 14 января), когда за окном снег, или всегда — по настройке.</summary>
        /// <summary>Снег «стряхивается» с края острова, когда он раскрылся/свернулся (после анимации размера).</summary>
        private void SnowBurstSoon(bool big)
        {
            if (!Snow.Active) return;
            var t = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(big ? 380 : 420) };
            t.Tick += (_, __) => { t.Stop(); Snow.Burst(big); };
            t.Start();
        }

        private static bool Within(DependencyObject d, DependencyObject parent)
        {
            for (; d != null; d = d is Visual || d is System.Windows.Media.Media3D.Visual3D ? VisualTreeHelper.GetParent(d) : LogicalTreeHelper.GetParent(d))
                if (d == parent) return true;
            return false;
        }

        /// <summary>Точка REC в чёлке: запись OBS или встроенная запись области (с таймером).</summary>
        /// <summary>
        /// Своя запись: какая кнопка плашки ближе к точке (координаты плашки). Зона шире самих кнопок —
        /// на всю высоту чёлки и с запасом по бокам, чтобы промах рядом не раскрывал остров.
        /// </summary>
        private FrameworkElement RecHit(Point p)
        {
            // IsVisible, а не Visibility: плашка лежит в строке покоя, и когда играет музыка или висит плашка, её не видно —
            // раньше невидимые кнопки всё равно ловили клики
            if (!RecChip.IsVisible || RecStop.Visibility != Visibility.Visible) return null;
            const double pad = 14;
            if (p.X < -pad || p.X > RecChip.ActualWidth + pad || p.Y < -12) return null;
            if (p.Y > RecChip.ActualHeight + 12) return null; // ниже чёлки — не наше
            double Center(FrameworkElement el) => el.TranslatePoint(new Point(el.ActualWidth / 2, 0), RecChip).X;
            double sys = Center(RecSys), mic = Center(RecMic);
            if (RecResume.Visibility == Visibility.Visible)
            {
                // на паузе: «стоп» | «продолжить» | таймер (таймер — тоже «продолжить»)
                double resumeL = RecResume.TranslatePoint(new Point(0, 0), RecChip).X;
                if (p.X < resumeL - 2) return RecStop;
                if (p.X <= (RecText.TranslatePoint(new Point(RecText.ActualWidth, 0), RecChip).X + RecSys.TranslatePoint(new Point(0, 0), RecChip).X) / 2) return RecResume;
                return Math.Abs(p.X - sys) <= Math.Abs(p.X - mic) ? RecSys : RecMic;
            }
            // таймер относится к «стопу»: всё левее середины между таймером и динамиком — стоп
            double stopEdge = RecText.TranslatePoint(new Point(RecText.ActualWidth, 0), RecChip).X;
            if (p.X <= (stopEdge + RecSys.TranslatePoint(new Point(0, 0), RecChip).X) / 2) return RecStop;
            return Math.Abs(p.X - sys) <= Math.Abs(p.X - mic) ? RecSys : RecMic;
        }

        /// <summary>Курсор (экранные пиксели) над кнопками своей записи — тогда «упор в край» не раскрывает остров.</summary>
        private bool CursorOverRecButtons(Win32.POINT sp)
        {
            if (RegionRecorder.Current == null || RecChip.Visibility != Visibility.Visible) return false;
            try { return RecHit(RecChip.PointFromScreen(new Point(sp.X, sp.Y))) != null; } catch { return false; }
        }

        private void UpdateRecChip()
        {
            bool own = RegionRecorder.Current != null;
            RecChip.Visibility = own || ObsService.Recording || ObsService.Streaming ? Visibility.Visible : Visibility.Collapsed;
            RecMic.Visibility = RecSys.Visibility = RecStop.Visibility = own ? Visibility.Visible : Visibility.Collapsed;
            bool paused = RegionRecorder.Current?.Paused == true;
            RecResume.Visibility = own && paused ? Visibility.Visible : Visibility.Collapsed;
            RecPauseGlyph.Visibility = paused ? Visibility.Collapsed : Visibility.Visible;
            RecStopGlyph.Visibility = paused ? Visibility.Visible : Visibility.Collapsed;
            RecStop.ToolTip = own ? (paused ? "Остановить и сохранить" : "Пауза (ещё раз — стоп)") : null;
            RecResume.ToolTip = "Продолжить запись";
            RecDot.Visibility = own ? Visibility.Collapsed : Visibility.Visible;
            RecChip.Padding = own ? new Thickness(2) : new Thickness(6, 1, 6, 1);
            RecChip.CornerRadius = new CornerRadius(own ? 15 : 8);
            RecText.Margin = new Thickness(own ? 7 : 4, 0, 0, 0);
            RecChip.ToolTip = null;
            if (own && RegionRecorder.Current is { } rec)
            {
                bool sys = rec.SysOn;
                RecSysIcon.Kind = sys ? "Volume" : "Mute";
                RecSysIcon.Foreground = (Brush)FindResource(sys ? "Success" : "Danger");
                RecSys.ToolTip = sys ? "Звук компьютера пишется · клик — заглушить" : "Звук компьютера заглушён · клик — включить";
                bool on = rec.MicOn;
                RecMicIcon.Kind = on ? "Mic" : "MicOff";
                // как на панели записи: зелёный — пишется, красный — выключен
                RecMicIcon.Foreground = (Brush)FindResource(on ? "Success" : "Danger");
                RecMic.ToolTip = on ? "Микрофон пишется · клик — выключить" : "Микрофон выключен · клик — включить";
            }
            if (!own) RecText.Text = ObsService.Streaming ? (ObsService.Recording ? "LIVE · REC" : "LIVE") : "REC";
            // во время своей записи остров в видео не попадает (даже если включено «видно на скриншотах»)
            if (_hwnd != IntPtr.Zero) Win32.SetWindowDisplayAffinity(_hwnd, own || !AppSettings.Current.ShowInCaptures ? 0x11u : 0u);
            if (State == IslandState.Collapsed) ShowCollapsedContent(false);
        }

        /// <summary>
        /// Для записи видео: принудительно включить декор контура. garland — гирлянда; beat — «танцующий край» с поддельным ритмом
        /// fakeBeatBpm (уд/мин; 0 — не подделывать, брать настоящий звук). Вызывать из любого потока; BenchFx(false, false) — вернуть как в настройках.
        /// </summary>
        public static void BenchFx(bool garland, bool beat, double fakeBeatBpm = 120, string garlandMode = null)
        {
            Helpers.IslandFx.ForceGarland = garland;
            Helpers.IslandFx.ForceGarlandMode = garlandMode; // «blink»/«wave»/«music»; null — как в настройках
            Helpers.IslandFx.ForceBeat = beat;
            Helpers.IslandFx.FakeBpm = beat ? fakeBeatBpm : 0;
            AppHost.Window?.Dispatcher.InvokeAsync(() => AppHost.Window.Fx.Refresh());
        }

        /// <summary>Почему снег идёт или нет — для подписи в настройках.</summary>
        public string SnowReason { get; private set; }

        private bool _lastWeatherSnow;
        private long _snowCheckAt; // когда последний раз пересчитывали снег (мс), см. Animate

        /// <summary>Заново применить настройки снега (количество, на весь экран, режим) без ожидания погоды.</summary>
        public void RefreshSnow() => UpdateSnow(_lastWeatherSnow);

        private DispatcherTimer _snowSeasonTimer;
        private Microsoft.Win32.PowerModeChangedEventHandler _snowPowerHandler;
        private Microsoft.Win32.UserPreferenceChangedEventHandler _snowPrefHandler;

        /// <summary>Раз в час и при пробуждении ПК перепроверяем дату сезона (ночь через Новый год, сон на много дней), а также настройку Windows «анимации».</summary>
        private void StartSnowSeasonWatch()
        {
            _snowSeasonTimer = new DispatcherTimer { Interval = TimeSpan.FromHours(1) };
            _snowSeasonTimer.Tick += (_, __) => RefreshSnow();
            _snowSeasonTimer.Start();
            // события статические и живут дольше окна — держим обработчики в полях, чтобы отписаться при закрытии
            _snowPowerHandler = (_, e) =>
            {
                if (e.Mode == Microsoft.Win32.PowerModes.Resume) Dispatcher.BeginInvoke(new Action(RefreshSnow));
            };
            _snowPrefHandler = (_, e) =>
            {
                if (e.Category == Microsoft.Win32.UserPreferenceCategory.General) Dispatcher.BeginInvoke(new Action(RefreshSnow));
            };
            Microsoft.Win32.SystemEvents.PowerModeChanged += _snowPowerHandler;
            Microsoft.Win32.SystemEvents.UserPreferenceChanged += _snowPrefHandler;
        }

        private void UpdateSnow(bool weatherSnow)
        {
            _lastWeatherSnow = weatherSnow;
            var st = AppSettings.Current;
            Snow.Amount = st.SnowAmount;
            Snow.PileSpeed = st.PileSpeed;
            // снег «на весь экран» не зависит от чёлки: OLED-прятание и свёрнутое состояние его не останавливают
            bool fullSnow = st.SnowFullScreen;
            Snow.IslandSnow = st.SnowEnabled && !_oledHidden;
            Snow.FullScreen = st.SnowFullScreen;
            Snow.WindowPilesEnabled = st.WindowSnowPiles;
            var mode = st.WinterSnow ?? "auto";
            var d = DateTime.Today;
            bool season = AppSettings.IsHolidaySeason(d); // даты сезона — из настроек («Праздники»)
            // «из-под острова» и «на весь экран» — независимы: можно оба сразу, можно только один
            bool any = st.SnowEnabled || st.SnowFullScreen;
            // в Windows отключены анимации — в режиме «Авто» снег не запускаем («Вкл» это обходит)
            bool calm = !SystemParameters.ClientAreaAnimation;
            bool on = any && (mode == "on" || (mode == "auto" && !calm && (season || weatherSnow)));
            string where = st.SnowEnabled && st.SnowFullScreen ? "из-под острова и на весь экран" : st.SnowFullScreen ? "на весь экран" : "из-под острова";
            SnowReason = mode == "off" || !any ? "снег выключен" : mode == "on" ? "снег идёт всегда (" + where + ")"
                : calm ? "снега нет — в Windows отключены анимации"
                : season ? "снег идёт " + where + " — сезон (" + AppSettings.SeasonText() + ")" : weatherSnow ? "снег идёт " + where + " — за окном снег" : "снега нет — не сезон и за окном не снег";
            Snow.Intensity = weatherSnow ? AppHost.Weather?.Precip ?? 0 : 0; // сильный снег за окном — гуще и с порывами
            bool hidden = _oledHidden || Scaler.Visibility != Visibility.Visible;
            bool hiddenForSnow = Scaler.Visibility != Visibility.Visible || (_oledHidden && !fullSnow);
            bool active = on && !hiddenForSnow;
            if (hiddenForSnow) Snow.Clear();
            string state = (active ? "идёт" : "нет") + " | остров=" + st.SnowEnabled + " весь экран=" + st.SnowFullScreen + " сугробы=" + st.WindowSnowPiles
                + " количество=" + st.SnowAmount + "% режим=" + mode + (season ? " сезон" : "") + (weatherSnow ? " снег за окном" : "") + (hidden ? " остров спрятан" : "");
            if (state != _snowState) { _snowState = state; Journal.Debug("snow", "снег: " + state); }
            if (Snow.Active == active) return;
            Snow.Active = active;
            Snow.Sync();
        }

        private string _snowState;

        public void ApplyAppearance()
        {
            var s = AppSettings.Current;
            try
            {
                bool sunset = Helpers.SunsetTheme.On;
                var c = sunset ? Helpers.SunsetTheme.Pink : Helpers.AccentPaint.Main(s.AccentHex);
                // все {DynamicResource Accent} обновятся сразу; градиентный акцент — переливается слева направо
                Application.Current.Resources["Accent"] = sunset ? new SolidColorBrush(c) : Helpers.AccentPaint.Brush(s.AccentHex);
                // в «Закате» полоски эквалайзера переливаются снизу вверх: бирюза → розовый; с градиентным акцентом — его цветами
                Brush barBrush = sunset ? new LinearGradientBrush(Helpers.SunsetTheme.Orange, Helpers.SunsetTheme.Pink, new Point(0, 1), new Point(0, 0)) : Helpers.AccentPaint.Brush(s.AccentHex, 90);
                foreach (var bar in new[] { Bar0, Bar1, Bar2, Bar3, Bar4, Bar5 }) bar.Background = barBrush;
                ThemeBack.Visibility = sunset ? Visibility.Visible : Visibility.Collapsed;
                // «матовое стекло»: в «Закате» карточки полупрозрачные — сквозь них просвечивают размытые пальмы и солнце
                var res = Application.Current.Resources;
                if (sunset)
                {
                    res["Card"] = Helpers.SunsetTheme.GlassCard();
                    res["CardBorder"] = Helpers.SunsetTheme.GlassBorder();
                    // чипы, сегменты и выбранное — в цветах заката: лиловое стекло, выбранное — неоново-розовое
                    // нейтральное стекло; розовый — только тонировкой выбранного, не заливкой
                    res["ChipBg"] = new SolidColorBrush(Color.FromArgb(0x24, 0xFF, 0xFF, 0xFF));
                    res["ChipHover"] = new SolidColorBrush(Color.FromArgb(0x38, 0xFF, 0xFF, 0xFF));
                    res["SelBg"] = new SolidColorBrush(Color.FromArgb(0x38, 0xF2, 0x67, 0x9F));
                    res["SelBorder"] = new SolidColorBrush(Color.FromArgb(0x99, 0xF2, 0x67, 0x9F));
                    // плашки иконок — светлое стекло, «колодцы» и подложка вкладок без карточек — то же стекло, что у карточек
                    res["Plate"] = new SolidColorBrush(Color.FromArgb(0x1E, 0xFF, 0xFF, 0xFF));
                    res["Well"] = Helpers.SunsetTheme.GlassCard();
                    res["Pane"] = Helpers.SunsetTheme.GlassCard();
                    res["PaneBorder"] = Helpers.SunsetTheme.GlassBorder();
                    res["PanePad"] = new Thickness(12);
                    // наведение и дорожки — тоже стеклом, а не серым #18181B
                    res["CardHover"] = new SolidColorBrush(Color.FromArgb(0x2E, 0xFF, 0xFF, 0xFF));
                    res["Track"] = new SolidColorBrush(Color.FromArgb(0x52, 0xFF, 0xFF, 0xFF));
                    res["Popup"] = new SolidColorBrush(Color.FromRgb(0x1C, 0x16, 0x22));
                    res["FocusBorder"] = new SolidColorBrush(Color.FromArgb(0xB0, 0xF2, 0x67, 0x9F));
                    // подписи светлее: на фото серый #8B8B95 тонет
                    res["Muted"] = new SolidColorBrush(Color.FromRgb(0xCF, 0xC7, 0xDA));
                    // градиент заката (розовый → оранжевый) вместо холодного фиолетового
                    TabIndicator.Background = new LinearGradientBrush(Color.FromArgb(0xE0, 0xFF, 0x6F, 0xA8), Color.FromArgb(0xE0, 0xFF, 0x8A, 0x5B), 0);
                }
                else
                {
                    foreach (var k in new[] { "Card", "CardBorder", "ChipBg", "ChipHover", "SelBg", "SelBorder", "Plate", "Well", "Pane", "PaneBorder", "PanePad", "Muted", "CardHover", "Track", "Popup", "FocusBorder" }) res.Remove(k);
                    // градиентный акцент виден и в пилюле выбранной вкладки (приглушённо — текст на ней белый)
                    var (ga, gb) = Helpers.AccentPaint.Parse(s.AccentHex);
                    TabIndicator.Background = gb is Color g2
                        ? new LinearGradientBrush(Color.FromArgb(0x66, ga.R, ga.G, ga.B), Color.FromArgb(0x66, g2.R, g2.G, g2.B), 0)
                        : new SolidColorBrush(Color.FromRgb(0x2A, 0x2A, 0x31));
                }
                ThemeBack.Background = sunset ? new ImageBrush(Helpers.SunsetTheme.Background(ExpandedSize.Width, ExpandedSize.Height)) { Stretch = Stretch.UniformToFill } : null;
            }
            catch { }
            byte a = (byte)Math.Round(255 * Math.Clamp(s.IslandOpacity, 0.5, 1.0));
            Island.Background = new SolidColorBrush(Color.FromArgb(a, 0, 0, 0));
            Edge.Fill = Island.Background;
            IslandShadow.Opacity = s.IslandOpacity;
            Buddy.Visibility = s.Character == "pixel" ? Visibility.Visible : Visibility.Collapsed;
            BuddyMedia.Visibility = BuddyTimer.Visibility = Buddy.Visibility; // Клоди и во время музыки, и с таймером
            Eyes.Visibility = s.Character == "eyes" ? Visibility.Visible : Visibility.Collapsed;
            ApplyScale();
            if (State == IslandState.Collapsed) ShowCollapsedContent(false);
        }

        private bool _aiBusy;
        private bool _hoverGrown;
        private readonly DispatcherTimer _ungrow = new() { Interval = TimeSpan.FromMilliseconds(260) };
        /// <summary>Остров был спрятан (OLED) до всплывашки — после неё прячемся снова, не показывая музыку и Клоди.</summary>
        private bool _hideAfterToast;

        /// <summary>Курсор над нашим выпадающим списком, меню или окном настроек.</summary>
        private bool CursorOverOurPopup()
        {
            if (!Win32.GetCursorPos(out var p)) return false;
            var h = WindowFromPoint(p);
            if (h == IntPtr.Zero || h == _hwnd) return false;
            Win32.GetWindowThreadProcessId(h, out uint pid);
            return pid == (uint)Environment.ProcessId;
        }

        /// <summary>Курсор у острова с запасом в несколько пикселей (чтобы край не «дрожал»).</summary>
        private bool CursorNearIsland(double margin)
        {
            if (!Win32.GetCursorPos(out var p)) return false;
            try
            {
                var tl = Island.PointToScreen(new Point(-margin, 0));
                var br = Island.PointToScreen(new Point(Island.ActualWidth + margin, Island.ActualHeight + margin));
                return p.X >= tl.X && p.X <= br.X && p.Y >= tl.Y - 2 && p.Y <= br.Y;
            }
            catch { return false; }
        }

        /// <summary>Клоди одевается по погоде за окном — или в наряд, выбранный в Настройках.</summary>
        // Animate зовёт это каждый кадр: Enum.TryParse и разбор погоды не нужны, пока не сменились выбор, погода и тема
        private static string _outfitKeyChosen; private static WeatherNow _outfitKeyWeather; private static bool _outfitKeySunset; private static Helpers.Outfit _outfitCached; private static bool _outfitHave;

        public static Helpers.Outfit OutfitForWeather()
        {
            var key = AppSettings.Current.BuddyOutfit;
            var weather = AppHost.Weather;
            bool sunset = Helpers.SunsetTheme.On;
            if (_outfitHave && ReferenceEquals(key, _outfitKeyChosen) && ReferenceEquals(weather, _outfitKeyWeather) && sunset == _outfitKeySunset) return _outfitCached;
            var res = ComputeOutfit();
            _outfitKeyChosen = key; _outfitKeyWeather = weather; _outfitKeySunset = sunset; _outfitCached = res; _outfitHave = true;
            return res;
        }

        private static Helpers.Outfit ComputeOutfit()
        {
            var chosen = AppSettings.Current.BuddyOutfit;
            if (!string.IsNullOrEmpty(chosen) && chosen != "auto" && Enum.TryParse<Helpers.Outfit>(chosen, out var o)) return o;
            var w = AppHost.Weather;
            var byWeather = WeatherOutfit(w);
            // тема «Закат»: в обычную погоду — гавайская рубашка и очки (дождевик, шапки и шарфы по погоде остаются)
            if (Helpers.SunsetTheme.On && byWeather is Helpers.Outfit.None or Helpers.Outfit.Sunny or Helpers.Outfit.Summer) return Helpers.Outfit.Tropic;
            return byWeather;
        }

        private static Helpers.Outfit WeatherOutfit(WeatherNow w)
        {
            if (w == null) return Helpers.Outfit.None;
            if (w.Code >= 95) return Helpers.Outfit.Storm;                                 // гроза — жёлтый дождевик
            bool rain = w.Code >= 51 && w.Code <= 67 || w.Code >= 80 && w.Code <= 82;
            if (rain) return Helpers.Outfit.Rain;
            if (w.Temp <= -10) return Helpers.Outfit.Frost;                                // мороз — ушанка
            if (w.Temp <= 3 || w.Code >= 71 && w.Code <= 77 || w.Code == 85 || w.Code == 86) return Helpers.Outfit.Winter;
            if (w.Temp >= 30) return Helpers.Outfit.Heat;                                  // жара — панама
            if (w.Temp >= 25) return Helpers.Outfit.Summer;
            if (w.Temp >= 15 && w.Code <= 2) return Helpers.Outfit.Sunny; // тепло и ясно — кепка
            if (w.Temp <= 12) return Helpers.Outfit.Autumn;                                // прохладно — берет и шарф
            return Helpers.Outfit.None;
        }
        private bool _pulsing;

        /// <summary>Будильник: чёлка переливается красным и серым и чуть «дышит».</summary>
        private void StartAlarmPulse()
        {
            if (_pulsing) return;
            _pulsing = true;
            var brush = new SolidColorBrush(Color.FromRgb(0x5A, 0x14, 0x18));
            Island.Background = brush;
            Edge.Fill = brush;
            brush.BeginAnimation(SolidColorBrush.ColorProperty, new ColorAnimation(Color.FromRgb(0x5A, 0x14, 0x18), Color.FromRgb(0x2A, 0x2A, 0x30), TimeSpan.FromMilliseconds(520))
            { AutoReverse = true, RepeatBehavior = RepeatBehavior.Forever, EasingFunction = new SineEase() });
            ToastIcon.BeginAnimation(OpacityProperty, new DoubleAnimation(1, 0.3, TimeSpan.FromMilliseconds(260)) { AutoReverse = true, RepeatBehavior = RepeatBehavior.Forever });
            foreach (var b in _characters) b.Mood = Helpers.Mood.Attention;
            Edge.Bristle = true; // край «ощетинивается» острыми дрожащими шипами
        }

        private void StopAlarmPulse()
        {
            if (!_pulsing) return;
            _pulsing = false;
            Edge.Bristle = false;
            ToastIcon.BeginAnimation(OpacityProperty, null);
            ToastIcon.Opacity = 1;
            ApplyAppearance(); // вернуть обычный чёрный фон
        }
        private DateTime _workingUntil = DateTime.MinValue, _nextWork = DateTime.Now.AddSeconds(40), _nextClaudeCheck;
        private bool _claudeRunning;

        /// <summary>
        /// Клоди иногда садится за ноутбук «писать код» — секунд на 25, раз в несколько минут.
        /// Если запущен Claude Code, работает заметно чаще.
        /// </summary>
        private void UpdateWorking(TimeSpan idle)
        {
            if (DateTime.Now >= _nextClaudeCheck)
            {
                _nextClaudeCheck = DateTime.Now.AddSeconds(15);
                // перебор процессов занимает заметное время — в фоне, чтобы чёлка не дёргалась раз в 15 с
                _ = Task.Run(() =>
                {
                    try
                    {
                        var procs = System.Diagnostics.Process.GetProcessesByName("claude");
                        _claudeRunning = procs.Length > 0;
                        foreach (var p in procs) p.Dispose();
                    }
                    catch { }
                });
            }
            if (DateTime.Now >= _nextWork && idle < TimeSpan.FromMinutes(4))
            {
                _workingUntil = DateTime.Now.AddSeconds(_claudeRunning ? 45 : 25);
                _nextWork = _workingUntil.AddSeconds(_claudeRunning ? 30 + _rnd.Next(60) : 120 + _rnd.Next(180));
            }
        }

        [System.Runtime.InteropServices.DllImport("user32.dll")]
        private static extern IntPtr WindowFromPoint(Win32.POINT p);

        [System.Runtime.InteropServices.StructLayout(System.Runtime.InteropServices.LayoutKind.Sequential)]
        private struct LASTINPUTINFO { public uint cbSize; public uint dwTime; }
        [System.Runtime.InteropServices.DllImport("user32.dll")]
        private static extern bool GetLastInputInfo(ref LASTINPUTINFO info);

        private static TimeSpan IdleTime()
        {
            var li = new LASTINPUTINFO { cbSize = 8 };
            if (!GetLastInputInfo(ref li)) return TimeSpan.Zero;
            return TimeSpan.FromMilliseconds(unchecked((uint)Environment.TickCount - li.dwTime));
        }

        /// <summary>Курсор над островом или над его всплывающими окнами (списки, меню)?</summary>
        private bool CursorOverIsland()
        {
            if (!Win32.GetCursorPos(out var p)) return true;
            try
            {
                var tl = Island.PointToScreen(new Point(0, 0));
                var br = Island.PointToScreen(new Point(Island.ActualWidth, Island.ActualHeight));
                if (p.X >= tl.X && p.X <= br.X && p.Y >= tl.Y - 2 && p.Y <= br.Y) return true;
            }
            catch { return true; }
            var h = WindowFromPoint(p);
            if (h != IntPtr.Zero && h != _hwnd)
            {
                Win32.GetWindowThreadProcessId(h, out uint pid);
                if (pid == (uint)Environment.ProcessId) return true; // наш выпадающий список или меню
            }
            return false;
        }

        private bool _mouseWasDown;

        /// <summary>Клик мимо открытого острова — сворачиваем (и прячем в OLED-режиме).</summary>
        private void CheckOutsideClick()
        {
            bool down = (Win32.GetAsyncKeyState(0x01) & 0x8000) != 0 || (Win32.GetAsyncKeyState(0x02) & 0x8000) != 0;
            if (down && !_mouseWasDown && State == IslandState.Expanded && !_pinned && !SuppressAutoCollapse && !CursorOverIsland())
                Collapse();
            _mouseWasDown = down;
        }

        private void OnDnd(object sender, RoutedEventArgs e)
        {
            AppSettings.Current.DoNotDisturb = DndChip.IsChecked == true;
            AppSettings.Current.Save();
            bool on = AppSettings.Current.DoNotDisturb;
            ToastBus.Show(new Toast
            {
                Title = on ? "Не беспокоить включено" : "Не беспокоить выключено", Subtitle = on ? "Уведомления приложений не покажутся" : "Снова показываю уведомления",
                Icon = Icons.Moon, On = on, ReplaceKey = "dnd", Important = true, Duration = TimeSpan.FromSeconds(2.5)
            });
        }

        // ===================== Всплывашки =====================

        /// <summary>Чужое уведомление сейчас будет видно в острове (панель не открыта, чёлка не спрятана над полноэкранным).</summary>
        public bool CanShowNotifications => State != IslandState.Expanded && !_fullscreenHidden;

        /// <summary>
        /// Стенд: показать образец плашки уведомления тем же путём, что и настоящие (минуя «Не беспокоить»).
        /// appId — AUMID («Microsoft.YourPhone_8wekyb3d8bbwe!YourPhoneNotifications_ph.telegra.Telegraph» — с телефона,
        /// значок тогда подберётся сам: значок ПК-приложения или монограмма); icon — свой значок (иначе NotificationApps.IconFor).
        /// Возвращает собранную плашку.
        /// </summary>
        public Toast ShowSampleNotification(string app, string title, string body, ImageSource icon = null, string appId = null, int count = 1)
        {
            bool phone = NotificationService.IsPhoneLink(app ?? "", appId);
            string name = NotificationApps.DisplayName(app, appId);
            icon ??= NotificationApps.IconFor(app, appId, null);
            var t = NotificationService.BuildToast(name, appId, title, body, icon, phone, count);
            EnqueueToast(t);
            return t;
        }

        private void EnqueueToast(Toast t)
        {
            if (t.Kind == ToastKind.Alarm && State == IslandState.Expanded && !_pinned) Collapse(); // будильник важнее открытой панели
            if (State == IslandState.Expanded && !t.Important) { Journal.Debug("toast", "не показана (панель открыта): " + ToastBus.LogTitle(t, 60)); return; }
            Journal.Debug("toast", "в очередь: " + ToastBus.LogTitle(t, 60) + ", сейчас " + State + (_currentToast != null ? " («" + ToastBus.LogTitle(_currentToast, 40) + "»)" : "") + ", в очереди " + _toasts.Count
                + (_fullscreenHidden ? ", чёлка скрыта в полноэкранном режиме" : "") + (AppSettings.Current.DoNotDisturb ? ", «Не беспокоить»" : ""));
            if (_currentToast?.Kind == ToastKind.Download && t.Kind != ToastKind.Download)
            {
                if (t.ReplaceKey != null)
                {
                    var queued = _toasts.Where(x => x.ReplaceKey != t.ReplaceKey).ToList();
                    _toasts.Clear();
                    foreach (var x in queued) _toasts.Enqueue(x);
                }
                _toasts.Enqueue(t);
                _toastTimer.Stop();
                NextToast();
                return;
            }
            if (t.ReplaceKey != null && _currentToast?.ReplaceKey == t.ReplaceKey && State == IslandState.Toast)
            {
                RenderToast(t);
                _toastTimer.Stop();
                _toastTimer.Interval = t.Duration;
                if (!(t.Kind == ToastKind.Notification && Island.IsMouseOver)) _toastTimer.Start(); // под курсором не гасим: запустится, когда курсор уйдёт
                return;
            }
            if (t.ReplaceKey != null)
            {
                var rest = _toasts.Where(x => x.ReplaceKey != t.ReplaceKey).ToList();
                _toasts.Clear();
                foreach (var x in rest) _toasts.Enqueue(x);
            }
            // Caps Lock и раскладка — мгновенные: не ждут в очереди за уведомлением (раньше приходили с задержкой в секунды).
            // Текущая плашка уступает место и показывается снова сразу после
            if ((t.Kind == ToastKind.Caps || t.Kind == ToastKind.Layout) && State == IslandState.Toast && _currentToast is { } cur
                && cur.Kind != ToastKind.Caps && cur.Kind != ToastKind.Layout && cur.Kind != ToastKind.Alarm && cur.Kind != ToastKind.Download)
            {
                var rest = _toasts.ToList();
                _toasts.Clear();
                _toasts.Enqueue(t);
                _toasts.Enqueue(cur);
                foreach (var x in rest) _toasts.Enqueue(x);
                _toastTimer.Stop();
                NextToast();
                return;
            }
            if (t.Kind == ToastKind.Caps || t.Kind == ToastKind.Layout)
            {
                // впереди очереди — сразу после текущей плашки
                var rest = _toasts.ToList();
                _toasts.Clear();
                _toasts.Enqueue(t);
                foreach (var x in rest) _toasts.Enqueue(x);
            }
            else _toasts.Enqueue(t);
            if (State == IslandState.Collapsed) NextToast();
            else UpdateToastMore();
        }

        /// <summary>«+N» у уведомления — сколько ещё уведомлений ждут своей очереди.</summary>
        private void UpdateToastMore()
        {
            int more = State == IslandState.Toast && _currentToast?.Kind == ToastKind.Notification ? _toasts.Count(x => x.Kind == ToastKind.Notification) : 0;
            ToastMoreBadge.Visibility = more > 0 ? Visibility.Visible : Visibility.Collapsed;
            if (more > 0) ToastMore.Text = "+" + more;
        }

        /// <summary>Наведение на уведомление: «×» в углу, текст чуть ярче — понятно, что плашка живая и кликабельная.</summary>
        private void SetToastHover(bool hover)
        {
            bool n = State == IslandState.Toast && _currentToast?.Kind == ToastKind.Notification;
            ToastCloseButton.Visibility = hover && n ? Visibility.Visible : Visibility.Collapsed;
            if (n && _currentToast.LaunchAppId != null) ToastSub.Foreground = hover ? Brushes.White : ToastSubDim;
            else ToastSub.Foreground = ToastSubDim;
        }

        private static readonly Brush ToastSubDim = Frozen(new SolidColorBrush(Color.FromRgb(0x8B, 0x8B, 0x95)));
        private static Brush Frozen(SolidColorBrush b) { b.Freeze(); return b; }

        private void OnToastClose(object sender, RoutedEventArgs e)
        {
            e.Handled = true;
            if (State != IslandState.Toast) return;
            _toastTimer.Stop();
            NextToast();
        }

        private void NextToast()
        {
            if (State == IslandState.Expanded) { _currentToast = null; return; }
            if (_toasts.Count == 0)
            {
                GlowStatus(null); // плашки кончились — подсветка гаснет
                if (_peekForToast && _fullscreenPeek)
                {
                    _peekForToast = false;
                    _peekTimer.Stop(); _peekTimer.Interval = TimeSpan.FromSeconds(1.2); _peekTimer.Start();
                }
                if (_currentToast?.Kind == ToastKind.Alarm) AlarmService.Stop();
                StopAlarmPulse();
                _currentToast = null;
                State = IslandState.Collapsed;
                if (_hideAfterToast && AppSettings.Current.OledMode && !Island.IsMouseOver)
                {
                    // уведомил — и сразу обратно за край, не переключаясь на музыку/Клоди
                    _hideAfterToast = false;
                    TryOledHide();
                    // содержимое меняем, когда остров уже уехал — чтобы не мелькала музыка
                    var later = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(380) };
                    later.Tick += (_, __) => { later.Stop(); if (State == IslandState.Collapsed) ShowCollapsedContent(false); };
                    later.Start();
                    return;
                }
                _hideAfterToast = false;
                ShowCollapsedContent(false);
                ScheduleOledHide();
                return;
            }
            var t = _toasts.Dequeue();
            if (_oledHidden) { _hideAfterToast = true; OledReveal(false); }
            State = IslandState.Toast;
            CollapsedView.Visibility = Visibility.Visible;
            IdleRow.Visibility = MediaRow.Visibility = TimerRow.Visibility = DownloadRow.Visibility = LoadRow.Visibility = Visibility.Collapsed;
            ToastRow.Visibility = Visibility.Visible;
            _lastRow = null;
            RevealRow(ToastRow);
            RenderToast(t);
            _toastTimer.Interval = t.Duration;
            if (!(t.Kind == ToastKind.Notification && Island.IsMouseOver)) _toastTimer.Start();
        }

        /// <summary>
        /// Плашка — ответ на действие самого пользователя (пипетка, снимок, таймер, голос, обновление) или ошибка:
        /// её видно даже поверх полноэкранной игры — остров выглядывает, пока она висит. Чужие уведомления,
        /// громкость, раскладка и Caps Lock в игре по-прежнему не показываются.
        /// </summary>
        /// <summary>Остров выглянул над полноэкранным ради плашки — спрятать вскоре после неё, а не через 10 с.</summary>
        private bool _peekForToast;

        private static bool PeeksOverFullscreen(Toast t) =>
            t.Important && (t.Kind is ToastKind.Success or ToastKind.Error or ToastKind.Alarm or ToastKind.Timer or ToastKind.Reminder
                            || t.Warning || t.ReplaceKey is "voice" or "update");

        private void RenderToast(Toast t)
        {
            _currentToast = t;
            if (_fullscreenHidden && PeeksOverFullscreen(t))
            {
                Journal.Debug("toast", "поверх полноэкранного: " + ToastBus.LogTitle(t, 60));
                PeekOverFullscreen();
                _peekForToast = true;
            }
            SetIslandRadius(18);
            if (t.Kind == ToastKind.Success) { Buddy.Cheer(); Edge.DropBead(); }
            if (t.Kind == ToastKind.Alarm) StartAlarmPulse(); else StopAlarmPulse();
            ToastTitle.Text = t.Title;
            ToastSub.Text = t.Subtitle ?? "";
            ToastSub.Visibility = string.IsNullOrEmpty(t.Subtitle) ? Visibility.Collapsed : Visibility.Visible;
            // чужое уведомление: отправитель жирным, справа серым — приложение; текст до двух строк с многоточием,
            // «Стикер» / «Фото» без текста — курсивом
            bool notification = t.Kind == ToastKind.Notification;
            ToastTitle.FontWeight = notification ? FontWeights.Bold : FontWeights.SemiBold;
            // давность — только у «залежавшихся» в очереди (свежее «только что» ничего не добавляет)
            string ago = notification && t.At is { } at && DateTime.Now - at > TimeSpan.FromSeconds(40) ? t.AgoText : "";
            string source = notification ? t.Source ?? "" : "";
            if (ago.Length > 0) source = source.Length > 0 ? source + " · " + ago : ago;
            ToastSource.Text = source;
            ToastSource.Visibility = source.Length > 0 ? Visibility.Visible : Visibility.Collapsed;
            UpdateToastMore();
            // длинное уведомление не влезает в две строки — полный текст в подсказке при наведении
            ToastRow.ToolTip = notification && ((t.Subtitle?.Length ?? 0) > 70 || t.Title.Length > 34) ? t.Title + (string.IsNullOrEmpty(t.Subtitle) ? "" : "\n" + t.Subtitle) : null;
            SetToastHover(Island.IsMouseOver);
            ToastSub.TextWrapping = notification ? TextWrapping.Wrap : TextWrapping.NoWrap;
            ToastSub.LineStackingStrategy = notification ? LineStackingStrategy.BlockLineHeight : LineStackingStrategy.MaxHeight;
            ToastSub.LineHeight = notification ? 17 : double.NaN;
            ToastSub.MaxHeight = notification ? 34 : double.PositiveInfinity;
            ToastSub.FontStyle = notification && t.SubtitlePlaceholder ? FontStyles.Italic : FontStyles.Normal;
            ToastPhoneBadge.Visibility = notification && t.FromPhone && t.Image != null ? Visibility.Visible : Visibility.Collapsed;
            ToastRow.Cursor = notification && t.LaunchAppId != null ? Cursors.Hand : null; // клик — открыть приложение
            ToastSpeed.Text = t.SpeedText ?? "";
            ToastSpeed.Visibility = string.IsNullOrEmpty(t.SpeedText) ? Visibility.Collapsed : Visibility.Visible;
            ToastEta.Text = t.EtaText ?? "";
            ToastEta.Visibility = string.IsNullOrEmpty(t.EtaText) ? Visibility.Collapsed : Visibility.Visible;
            ToastIcon.Data = t.Icon;
            ToastIcon.Foreground = t.Kind == ToastKind.Alarm ? new SolidColorBrush(Color.FromRgb(0xF8, 0x71, 0x71))
                : t.Icon == Icons.Pipette || t.Icon == Icons.Shield ? new SolidColorBrush(t.Accent)
                : (Brush)FindResource("Fg");
            ToastImage.Source = t.Image;
            bool weatherIcon = !string.IsNullOrEmpty(t.WeatherKind);
            if (weatherIcon) ToastWeather.Kind = t.WeatherKind;
            ToastWeather.Visibility = weatherIcon ? Visibility.Visible : Visibility.Collapsed; // анимированная погода в предупреждении
            bool swatch = t.Swatch.HasValue;
            ToastSwatch.Visibility = swatch ? Visibility.Visible : Visibility.Collapsed;
            if (swatch) ToastSwatchFill.Background = new SolidColorBrush(t.Swatch.Value);
            // плитка значка — карточка #0E0E10; у квадратика цвета подложки нет, у него своя рамка
            // та же всплывашка обновилась (Caps Lock вкл → выкл) — плитка перетечёт из прошлого цвета, а не с нуля
            bool sameToast = State == IslandState.Toast && (t.ReplaceKey ?? t.Kind + "|" + t.Title) == _lastToastKey && t.ReplaceKey != null;
            _tileFromBg = sameToast ? TileColorOf(ToastIconBox.Background) : null;
            _tileFromFg = sameToast ? TileColorOf(ToastIcon.Foreground) : null;
            ToastIconBox.Background = swatch ? Brushes.Transparent : new SolidColorBrush(Color.FromRgb(0x0E, 0x0E, 0x10));
            ToastTitle.Foreground = (Brush)FindResource("Fg");
            ToastSpeed.Foreground = (Brush)FindResource("Fg");
            ToastIcon.Visibility = t.Image == null && !weatherIcon && !swatch ? Visibility.Visible : Visibility.Collapsed;
            bool download = t.Kind == ToastKind.Download && t.Progress.HasValue;
            ToastRingTrack.Visibility = download ? Visibility.Visible : Visibility.Collapsed;
            if (!download) ToastRing.Data = null;
            ToastRing.Visibility = download ? Visibility.Visible : Visibility.Collapsed;
            bool compact = string.IsNullOrEmpty(t.Subtitle) && !t.Progress.HasValue;
            // плитка-значок: скруглённый квадрат 36 (одна строка) / 40 (две строки) / 48 (пипетка), как в макете
            double tile = swatch ? 48 : download ? 40 : compact ? 36 : 40;
            ToastIconBox.Width = ToastIconBox.Height = tile;
            // значок приложения в уведомлении — скруглённый квадрат с радиусом ~8, как значки в «Пуске»
            bool appIcon = notification && t.Image != null;
            ToastIconBox.CornerRadius = new CornerRadius(download || t.RoundImage ? tile / 2 : swatch ? 14 : appIcon ? 9 : 12);
            ToastIcon.Width = ToastIcon.Height = tile >= 40 ? 18 : 17;
            // по дорожке (она снаружи плитки); у кольца отступ −3, поэтому центр сдвинут на 3
            if (download) ToastRing.Data = ProgressArc(Math.Clamp(t.Progress.Value, 0, 1), tile / 2 + 3, tile / 2 + 3, tile / 2 + 2);
            // своё цветное кольцо (обновление Isle — зелёное); загрузки Steam и браузера — цветом акцента, как раньше
            bool tinted = download && t.Accent != Color.FromRgb(0xEC, 0xEC, 0xF1);
            if (tinted)
            {
                ToastRing.Stroke = new SolidColorBrush(t.Accent);
                ToastRingTrack.Stroke = new SolidColorBrush(Color.FromArgb(0x55, t.Accent.R, t.Accent.G, t.Accent.B));
                ToastIcon.Foreground = new SolidColorBrush(t.Accent);
            }
            else
            {
                ToastRing.SetResourceReference(System.Windows.Shapes.Shape.StrokeProperty, "Accent");
                ToastRingTrack.Stroke = new SolidColorBrush(Color.FromRgb(0x55, 0x55, 0x5F));
            }
            ToastBar.Visibility = t.Progress.HasValue && !download ? Visibility.Visible : Visibility.Collapsed;
            ToastFolderButton.Tag = t;
            bool hasFolder = (!string.IsNullOrWhiteSpace(t.FolderPath) && Directory.Exists(t.FolderPath)) || (!string.IsNullOrEmpty(t.FilePath) && File.Exists(t.FilePath));
            ToastFolderButton.Visibility = hasFolder ? Visibility.Visible : Visibility.Collapsed;
            ToastEditButton.Tag = t;
            ToastEditButton.Visibility = t.EditImage != null || (t.EditFromFile && File.Exists(t.FilePath)) ? Visibility.Visible : Visibility.Collapsed;
            bool alarmButtons = t.Kind == ToastKind.Alarm && t.RepeatTimer.HasValue;
            if (alarmButtons && ToastAlarmButtons.Visibility != Visibility.Visible) PopAlarmButtons();
            ToastAlarmButtons.Visibility = alarmButtons ? Visibility.Visible : Visibility.Collapsed;
            PlayToastStatus(t);

            double textLen = Math.Max(t.Title.Length + (t.SpeedText?.Length ?? 0) + 2, (t.Subtitle ?? "").Length * 0.86);
            if (notification)
            {
                // заголовок + приложение в одной строке; длинный текст не растягивает плашку, а переносится на вторую строку
                double head = t.Title.Length + (string.IsNullOrEmpty(t.Source) ? 0 : Math.Min(t.Source.Length, 22) * 0.8 + 2);
                textLen = Math.Max(head, Math.Min((t.Subtitle ?? "").Length * 0.86, 44));
            }
            double w = Math.Clamp(tile + 64 + textLen * 8.3, compact ? 230 : 280, notification ? 460 : 600);
            if (t.Progress.HasValue) w = Math.Max(w, 360);
            if (ToastFolderButton.Visibility == Visibility.Visible || ToastEditButton.Visibility == Visibility.Visible) w += 38;
            if (alarmButtons) w = Math.Max(w, 250) + 128;
            double h = swatch ? 72 : compact ? 56 : 64;
            // текст уведомления не влезает в строку — плашка выше на вторую строку
            if (notification && !compact && (t.Subtitle ?? "").Length * 6.9 > w - 16 * 2 - tile - 12) h += 17;
            if (ToastFolderButton.Visibility == Visibility.Visible && ToastEditButton.Visibility == Visibility.Visible) h = Math.Max(h, 70);
            // запись голоса — вместо полоски волна, как в ChatGPT
            bool voiceWave = t.ReplaceKey == "voice" && AppHost.Voice?.Recording == true;
            if (voiceWave && VoiceWave.Visibility != Visibility.Visible) VoiceWave.Clear();
            VoiceWave.Visibility = voiceWave ? Visibility.Visible : Visibility.Collapsed;
            // вместо значка микрофона — Клоди, который слушает (если персонаж включён)
            bool buddyListens = voiceWave && AppSettings.Current.Character == "pixel";
            ToastBuddy.Visibility = buddyListens ? Visibility.Visible : Visibility.Collapsed;
            if (buddyListens) ToastIcon.Visibility = Visibility.Collapsed; else ToastBuddy.Voice = 0;
            if (voiceWave) { ToastBar.Visibility = Visibility.Collapsed; h += 34; w = Math.Max(w, 320); } // волна повыше — есть куда расти
            double imageSize = tile;
            // обложка игры — круглая миниатюра (заполняет круг, без полос), остальные картинки — скруглённый квадрат
            ToastImage.Stretch = t.RoundImage ? Stretch.UniformToFill : Stretch.Uniform;
            // мелкую растровую иконку не растягиваем на всю плитку (мыло), но и меньше 3/4 плитки не рисуем — терялась
            ToastImage.Width = ToastImage.Height = double.NaN;
            if (notification && !t.RoundImage && t.Image is System.Windows.Media.Imaging.BitmapSource nativeBmp && nativeBmp.PixelWidth > 0)
            {
                double physPerDip = VisualTreeHelper.GetDpi(this).DpiScaleX * ScaleT.ScaleX;
                double nw = nativeBmp.PixelWidth / physPerDip, nh = nativeBmp.PixelHeight / physPerDip;
                if (nw < imageSize - 4 && nh < imageSize - 4)
                {
                    double up = Math.Max(1, imageSize * 0.75 / Math.Max(nw, nh));
                    ToastImage.Width = nw * up; ToastImage.Height = nh * up;
                }
            }
            ToastImage.Clip = t.Image == null ? null : t.RoundImage
                ? new EllipseGeometry(new Point(imageSize / 2, imageSize / 2), imageSize / 2, imageSize / 2)
                : new RectangleGeometry(new Rect(1, 1, imageSize - 2, imageSize - 2), ToastIconBox.CornerRadius.TopLeft - 1, ToastIconBox.CornerRadius.TopLeft - 1);
            if (t.Progress.HasValue)
            {
                double barW = w - 16 * 2 - tile - 12;
                ToastBarFill.BeginAnimation(WidthProperty, new DoubleAnimation(Math.Clamp(t.Progress.Value, 0, 1) * barW, TimeSpan.FromMilliseconds(160)));
            }
            AnimateSize(w, h, 360);
            PlayToastEntrance(t);
        }

        private string _lastToastKey;

        /// <summary>
        /// Появление содержимого всплывашки: съезжает сверху и проявляется (360 мс, ease-out, как в макете).
        /// Повторные всплывашки того же вида (громкость колёсиком, раскладка) не анимируются заново — только обновляются.
        /// </summary>
        private void PlayToastEntrance(Toast t)
        {
            string key = t.ReplaceKey ?? t.Kind + "|" + t.Title;
            bool same = key == _lastToastKey && State == IslandState.Toast;
            _lastToastKey = key;
            if (ToastRow.RenderTransform is not TranslateTransform shift) ToastRow.RenderTransform = shift = new TranslateTransform();
            var ease = new QuinticEase { EasingMode = EasingMode.EaseOut };
            if (!same)
            {
                ToastRow.BeginAnimation(OpacityProperty, new DoubleAnimation(0, 1, TimeSpan.FromMilliseconds(300)) { EasingFunction = ease });
                shift.BeginAnimation(TranslateTransform.YProperty, new DoubleAnimation(-8, 0, TimeSpan.FromMilliseconds(360)) { EasingFunction = ease });
            }
            AnimateToastGlyph(t, same);
            // пипетка: зелёная «змейка» прорисовывается по краю плитки и замыкается (~1,1 с)
            // снимок/обложка с результатом: цветная «змейка» обегает картинку — зелёная (готово) или красная (ошибка)
            bool imageTile = t.Image != null && !t.Swatch.HasValue && (t.Kind == ToastKind.Success || IsErrorToast(t));
            ToastSnake.Visibility = t.Swatch.HasValue || imageTile ? Visibility.Visible : Visibility.Collapsed;
            if (imageTile)
            {
                double tile = ToastIconBox.Width, rad = ToastIconBox.CornerRadius.TopLeft;
                ToastSnake.Stroke = new SolidColorBrush(IsErrorToast(t) ? Color.FromRgb(0xF8, 0x71, 0x71) : Color.FromRgb(0x4A, 0xDE, 0x80));
                ToastSnake.RadiusX = ToastSnake.RadiusY = rad;
                double per = (4 * Math.Max(0, tile - 2 * rad) + 2 * Math.PI * rad) / ToastSnake.StrokeThickness;
                ToastSnake.StrokeDashArray = new DoubleCollection { per, per };
                ToastSnake.BeginAnimation(System.Windows.Shapes.Shape.StrokeDashOffsetProperty, new DoubleAnimation(per, 0, TimeSpan.FromMilliseconds(900))
                { BeginTime = TimeSpan.FromMilliseconds(140), EasingFunction = new CubicEase { EasingMode = EasingMode.EaseInOut } });
            }
            if (t.Swatch.HasValue)
            {
                ToastSnake.Stroke = new SolidColorBrush(Color.FromRgb(0x4A, 0xDE, 0x80));
                ToastSnake.RadiusX = ToastSnake.RadiusY = 14;
                double perimeter = (4 * (48 - 28) + 2 * Math.PI * 14) / ToastSnake.StrokeThickness; // в толщинах линии
                ToastSnake.StrokeDashArray = new DoubleCollection { perimeter, perimeter };
                ToastSnake.BeginAnimation(System.Windows.Shapes.Shape.StrokeDashOffsetProperty, new DoubleAnimation(perimeter, 0, TimeSpan.FromMilliseconds(1100))
                { BeginTime = TimeSpan.FromMilliseconds(120), EasingFunction = new CubicEase { EasingMode = EasingMode.EaseInOut } });
                if (ToastSwatchFill.RenderTransform is not ScaleTransform pop)
                {
                    ToastSwatchFill.RenderTransform = pop = new ScaleTransform(1, 1);
                    ToastSwatchFill.RenderTransformOrigin = new Point(0.5, 0.5);
                }
                var grow = new DoubleAnimationUsingKeyFrames { Duration = TimeSpan.FromMilliseconds(420) };
                grow.KeyFrames.Add(new EasingDoubleKeyFrame(0.3, KeyTime.FromTimeSpan(TimeSpan.Zero)));
                grow.KeyFrames.Add(new EasingDoubleKeyFrame(1.12, KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(260)), new QuinticEase { EasingMode = EasingMode.EaseOut }));
                grow.KeyFrames.Add(new EasingDoubleKeyFrame(1, KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(420)), new SineEase { EasingMode = EasingMode.EaseInOut }));
                pop.BeginAnimation(ScaleTransform.ScaleXProperty, grow);
                pop.BeginAnimation(ScaleTransform.ScaleYProperty, grow);
            }
        }

        /// <summary>
        /// «Живые» значки: будильник — красный колокольчик раскачивается ±22°, «Не беспокоить» — луна покачивается,
        /// низкий заряд — значок пульсирует, Wi-Fi подключён и текст распознан — значок «выпрыгивает».
        /// </summary>
        private void AnimateToastGlyph(Toast t, bool same)
        {
            if (same) return; // та же всплывашка обновилась (будильник, громкость) — анимацию значка не сбрасываем
            var scale = ToastIconScale();
            var rot = (RotateTransform)((TransformGroup)ToastIcon.RenderTransform).Children[1];
            rot.BeginAnimation(RotateTransform.AngleProperty, null);
            ToastIcon.RenderTransformOrigin = new Point(0.5, 0.5);
            scale.BeginAnimation(ScaleTransform.ScaleXProperty, null);
            scale.BeginAnimation(ScaleTransform.ScaleYProperty, null);

            if (t.Kind == ToastKind.Alarm && t.Icon == Icons.Bell)
            {
                ToastIcon.Foreground = new SolidColorBrush(Color.FromRgb(0xF8, 0x71, 0x71)); // таймер и будильник — красные
                Swing(22, 450, RepeatBehavior.Forever, new Point(0.5, 0.15));
            }
            else if (t.Icon == Icons.Moon)
                Swing(10, 1200, new RepeatBehavior(2), new Point(0.5, 0.5));
            else if (t.Kind == ToastKind.Error && (t.Icon == Icons.Battery || (t.ReplaceKey?.StartsWith("devbat:") ?? false))) // садится ноутбук или мышь/наушники
            {
                var pulse = new DoubleAnimation(1, 0.82, TimeSpan.FromMilliseconds(500)) { AutoReverse = true, RepeatBehavior = RepeatBehavior.Forever, EasingFunction = new SineEase { EasingMode = EasingMode.EaseInOut } };
                scale.BeginAnimation(ScaleTransform.ScaleXProperty, pulse);
                scale.BeginAnimation(ScaleTransform.ScaleYProperty, pulse);
            }
            else if (t.Kind == ToastKind.Success && t.Icon != Icons.Pipette)
            {
                var pop = new DoubleAnimationUsingKeyFrames { Duration = TimeSpan.FromMilliseconds(520), BeginTime = TimeSpan.FromMilliseconds(120) };
                pop.KeyFrames.Add(new EasingDoubleKeyFrame(0.5, KeyTime.FromTimeSpan(TimeSpan.Zero)));
                pop.KeyFrames.Add(new EasingDoubleKeyFrame(1.12, KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(300)), new QuinticEase { EasingMode = EasingMode.EaseOut }));
                pop.KeyFrames.Add(new EasingDoubleKeyFrame(1, KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(520)), new SineEase { EasingMode = EasingMode.EaseInOut }));
                scale.BeginAnimation(ScaleTransform.ScaleXProperty, pop);
                scale.BeginAnimation(ScaleTransform.ScaleYProperty, pop);
            }
        }

        /// <summary>Поворот и масштаб значка всплывашки (одна группа трансформаций, чтобы анимации не мешали друг другу).</summary>
        private ScaleTransform ToastIconScale()
        {
            if (ToastIcon.RenderTransform is TransformGroup g && g.Children.Count == 2 && g.Children[0] is ScaleTransform existing) return existing;
            var sc = new ScaleTransform(1, 1);
            var group = new TransformGroup();
            group.Children.Add(sc);
            group.Children.Add(new RotateTransform(0));
            ToastIcon.RenderTransform = group;
            ToastIcon.RenderTransformOrigin = new Point(0.5, 0.5);
            return sc;
        }

        private void Swing(double degrees, int periodMs, RepeatBehavior repeat, Point origin)
        {
            ToastIconScale();
            var rot = (RotateTransform)((TransformGroup)ToastIcon.RenderTransform).Children[1];
            ToastIcon.RenderTransformOrigin = origin;
            var a = new DoubleAnimationUsingKeyFrames { Duration = TimeSpan.FromMilliseconds(periodMs), RepeatBehavior = repeat };
            var ease = new SineEase { EasingMode = EasingMode.EaseInOut };
            a.KeyFrames.Add(new EasingDoubleKeyFrame(0, KeyTime.FromPercent(0)));
            a.KeyFrames.Add(new EasingDoubleKeyFrame(degrees, KeyTime.FromPercent(0.25), ease));
            a.KeyFrames.Add(new EasingDoubleKeyFrame(-degrees, KeyTime.FromPercent(0.75), ease));
            a.KeyFrames.Add(new EasingDoubleKeyFrame(0, KeyTime.FromPercent(1), ease));
            rot.BeginAnimation(RotateTransform.AngleProperty, a);
        }

        /// <summary>Таймер вышел → «Ещё раз»: выключить звонок и запустить таймер на то же время.</summary>
        private void OnToastRepeat(object sender, RoutedEventArgs e)
        {
            var total = _currentToast?.RepeatTimer;
            AlarmService.Stop();
            if (total is TimeSpan t && t > TimeSpan.Zero) AppHost.Timer?.StartNew(t);
            e.Handled = true;
        }

        /// <summary>Таймер вышел → ✓: просто выключить.</summary>
        private void OnToastDone(object sender, RoutedEventArgs e)
        {
            AlarmService.Stop();
            e.Handled = true;
        }

        /// <summary>Кнопки выезжают справа с лёгкой пружиной — по очереди.</summary>
        private void PopAlarmButtons()
        {
            int k = 0;
            foreach (FrameworkElement b in new FrameworkElement[] { ToastRepeatButton, ToastDoneButton })
            {
                var st = new ScaleTransform(0.6, 0.6);
                var tt = new TranslateTransform(14, 0);
                b.RenderTransformOrigin = new Point(0.5, 0.5);
                var group = new TransformGroup();
                group.Children.Add(st); group.Children.Add(tt);
                b.RenderTransform = group;
                var delay = TimeSpan.FromMilliseconds(120 + 70 * k++);
                var ease = new BackEase { Amplitude = 0.5, EasingMode = EasingMode.EaseOut };
                var dur = TimeSpan.FromMilliseconds(380);
                st.BeginAnimation(ScaleTransform.ScaleXProperty, new DoubleAnimation(0.6, 1, dur) { BeginTime = delay, EasingFunction = ease });
                st.BeginAnimation(ScaleTransform.ScaleYProperty, new DoubleAnimation(0.6, 1, dur) { BeginTime = delay, EasingFunction = ease });
                tt.BeginAnimation(TranslateTransform.XProperty, new DoubleAnimation(14, 0, dur) { BeginTime = delay, EasingFunction = ease });
                b.Opacity = 0;
                b.BeginAnimation(OpacityProperty, new DoubleAnimation(0, 1, TimeSpan.FromMilliseconds(200)) { BeginTime = delay });
            }
        }

        /// <summary>
        /// Открыть Проводник с выделенным файлом. Путь приводим к виду Windows: OBS отдаёт его с прямыми слешами
        /// («C:/Users/…/Videos/запись.mp4»), а Проводник такой путь в /select не понимает и открывает своё место
        /// по умолчанию — у кого-то это рабочий стол.
        /// </summary>
        public static void ShowInExplorer(string file)
        {
            var path = Path.GetFullPath(file.Replace('/', '\\'));
            Journal.Info("files", "показать файл в Проводнике"); // путь не пишем: в нём имя пользователя и название файла
            Isle.Services.SystemControls.Start("explorer.exe", "/select,\"" + path + "\"");
        }

        private void OnToastFolder(object sender, RoutedEventArgs e)
        {
            e.Handled = true;
            if (ToastFolderButton.Tag is not Toast t) return;
            try
            {
                // снимок — открыть Проводник с выделенным файлом; игра — её папку
                if (!string.IsNullOrEmpty(t.FilePath) && File.Exists(t.FilePath))
                    ShowInExplorer(t.FilePath);
                else if (!string.IsNullOrWhiteSpace(t.FolderPath) && Directory.Exists(t.FolderPath))
                    Isle.Services.SystemControls.Start(new System.Diagnostics.ProcessStartInfo(t.FolderPath) { UseShellExecute = true });
            }
            catch (Exception ex) { App.Trace("не удалось открыть папку: " + ex.Message); }
        }

        private async void OnToastEdit(object sender, RoutedEventArgs e)
        {
            e.Handled = true;
            if (ToastEditButton.Tag is not Toast t) return;
            try
            {
                var img = t.EditImage;
                if (img == null && t.EditFromFile)
                {
                    // полный размер картинки для редактора декодируем на пуле потоков, а не на UI
                    var path = t.FilePath;
                    img = await Task.Run<System.Windows.Media.Imaging.BitmapSource>(() =>
                    {
                        if (!File.Exists(path)) return null;
                        var b = new System.Windows.Media.Imaging.BitmapImage();
                        b.BeginInit(); b.CacheOption = System.Windows.Media.Imaging.BitmapCacheOption.OnLoad; b.CreateOptions = System.Windows.Media.Imaging.BitmapCreateOptions.IgnoreImageCache; b.UriSource = new Uri(path); b.EndInit(); b.Freeze();
                        return b;
                    });
                }
                if (img != null) new Overlays.ImageEditor(img, t.FilePath).Show();
            }
            catch (Exception ex) { App.Log("editor: " + ex); }
        }

        private static readonly System.Text.RegularExpressions.Regex FailTitle =
            new(@"^(Не |Ошибка|Тишина|Слишком коротко|Нет |✗|Лимит ИИ закончился)", System.Text.RegularExpressions.RegexOptions.Compiled);

        /// <summary>
        /// Итог действия видно сразу: получилось — значок зелёный и «подпрыгивает»,
        /// не вышло — красный и качается из стороны в сторону (как «нет» головой).
        /// </summary>
        /// <summary>
        /// Цветная подсветка чёлки под всплывашку: вспышка (180 мс) → мягко гаснет до едва заметной, пока плашка видна.
        /// null — погасить (обычная всплывашка или плашек больше нет).
        /// </summary>
        /// <summary>Цвет текущей подсветки плашки — «жидкий» край под ней красится в тот же цвет.</summary>
        private Color? _glowColor;

        private void GlowStatus(Color? c)
        {
            if (c is Color gc) _glowColor = gc;
            if (c is not Color col)
            {
                StatusGlow.BeginAnimation(OpacityProperty, new DoubleAnimation(0, TimeSpan.FromMilliseconds(260)) { EasingFunction = new SineEase() });
                return;
            }
            // рамка только по внешнему контуру (бока и низ): сверху остров «выезжает» из края экрана, там линии быть не должно —
            // иначе казалось, что остров обрезан. Бока у верха плавно гаснут
            StatusGlow.BorderThickness = new Thickness(1.5, 0, 1.5, 1.5);
            StatusGlow.BorderBrush = new LinearGradientBrush(new GradientStopCollection
            {
                new GradientStop(Color.FromArgb(0x00, col.R, col.G, col.B), 0.0),
                new GradientStop(Color.FromArgb(0xB0, col.R, col.G, col.B), 0.6),
                new GradientStop(Color.FromArgb(0xB0, col.R, col.G, col.B), 1.0),
            }, 90);
            StatusGlow.Background = new LinearGradientBrush(new GradientStopCollection
            {
                new GradientStop(Color.FromArgb(0x00, col.R, col.G, col.B), 0.0),
                new GradientStop(Color.FromArgb(0x14, col.R, col.G, col.B), 0.55),
                new GradientStop(Color.FromArgb(0x3C, col.R, col.G, col.B), 1.0),
            }, 90);
            var a = new DoubleAnimationUsingKeyFrames { Duration = TimeSpan.FromMilliseconds(1400) };
            a.KeyFrames.Add(new EasingDoubleKeyFrame(StatusGlow.Opacity, KeyTime.FromTimeSpan(TimeSpan.Zero)));
            a.KeyFrames.Add(new EasingDoubleKeyFrame(1, KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(180)), new CubicEase { EasingMode = EasingMode.EaseOut }));
            a.KeyFrames.Add(new EasingDoubleKeyFrame(0.45, KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(1400)), new SineEase { EasingMode = EasingMode.EaseInOut }));
            StatusGlow.BeginAnimation(OpacityProperty, a);
        }

        private void PlayToastStatus(Toast t)
        {
            // надпись вместо значка (раскладка) и «включено / выключено» для переключателей
            bool badge = !string.IsNullOrEmpty(t.Badge);
            ToastBadge.Text = t.Badge ?? "";
            ToastBadge.Visibility = badge ? Visibility.Visible : Visibility.Collapsed;
            if (badge) ToastIcon.Visibility = Visibility.Collapsed;
            // косая черта — только у микрофона (своего «выключенного» значка нет); остальные выключенные просто серые
            ToastOffSlash.Visibility = t.On == false && !badge && t.Icon == Icons.Mic ? Visibility.Visible : Visibility.Collapsed;
            var grey = new SolidColorBrush(Color.FromRgb(0x8B, 0x8B, 0x95));
            if (t.On.HasValue)
            {
                double box = ToastIconBox.Width;
                ToastOffSlash.X1 = ToastOffSlash.Y1 = box * 0.26; ToastOffSlash.X2 = ToastOffSlash.Y2 = box * 0.74;
                // по макету: включено — белая плитка и чёрный значок; выключено — тёмная плитка, серые значок и текст
                // плитка плавно перетекает: тёмная ↔ белая (Caps Lock, микрофон, VPN, «Не беспокоить»…)
                AnimateTile(t.On.Value ? Color.FromRgb(0xEC, 0xEC, 0xF1) : Color.FromRgb(0x0E, 0x0E, 0x10),
                            t.On.Value ? Colors.Black : Color.FromRgb(0x8B, 0x8B, 0x95));
                if (!t.On.Value) { ToastTitle.Foreground = grey; ToastSpeed.Foreground = grey; }
            }
            if (badge) ToastBadge.Foreground = (Brush)FindResource("Fg"); // раскладка: код «RU» белым на тёмной плитке

            bool error = IsErrorToast(t);
            bool warning = !error && t.Warning;
            bool success = !error && !warning && t.Kind == ToastKind.Success;
            // Как у Caps Lock: состояние видно по всей плитке, а не только по значку.
            // Получилось — зелёная плитка, не получилось — красная, «внимание» — янтарная; значок на ней тёмный.
            bool plainTile = !t.On.HasValue && !badge && ToastIcon.Visibility == Visibility.Visible && t.Icon != Icons.Pipette
                             && !(t.Kind == ToastKind.Alarm);
            GlowStatus(error ? Color.FromRgb(0xF8, 0x71, 0x71) : warning ? Color.FromRgb(0xFB, 0xBF, 0x24) : success ? Color.FromRgb(0x4A, 0xDE, 0x80) : (Color?)null);
            // заголовок — в цвет состояния (светлый оттенок, чтобы читался на тёмном)
            if (error) ToastTitle.Foreground = new SolidColorBrush(Color.FromRgb(0xFC, 0xA5, 0xA5));
            else if (warning) ToastTitle.Foreground = new SolidColorBrush(Color.FromRgb(0xFD, 0xE6, 0x8A));
            else if (success) ToastTitle.Foreground = new SolidColorBrush(Color.FromRgb(0x86, 0xEF, 0xAC));
            if (plainTile && (error || success || warning))
            {
                var (bg, fg) = error ? (Color.FromRgb(0xF8, 0x71, 0x71), Color.FromRgb(0x2B, 0x0A, 0x0A))
                             : warning ? (Color.FromRgb(0xFB, 0xBF, 0x24), Color.FromRgb(0x2B, 0x1D, 0x02))
                             : (Color.FromRgb(0x4A, 0xDE, 0x80), Color.FromRgb(0x06, 0x25, 0x12));
                AnimateTile(bg, fg);
            }
            // переключатель «включился» — короткий «прыжок», чтобы смена была заметна
            if (t.On == true || badge) success = true;
            if (ToastIconBox.RenderTransform is not TransformGroup tg)
            {
                tg = new TransformGroup();
                tg.Children.Add(new ScaleTransform(1, 1));
                tg.Children.Add(new TranslateTransform());
                ToastIconBox.RenderTransform = tg;
                ToastIconBox.RenderTransformOrigin = new Point(0.5, 0.5);
            }
            var sc = (ScaleTransform)tg.Children[0];
            var tr = (TranslateTransform)tg.Children[1];
            sc.BeginAnimation(ScaleTransform.ScaleXProperty, null); sc.BeginAnimation(ScaleTransform.ScaleYProperty, null);
            tr.BeginAnimation(TranslateTransform.XProperty, null);
            // Анимации стартуют чуть позже, чем чёлка начинает расти (иначе две анимации в первый кадр — рывок),
            // и движутся мягко: без резких скачков масштаба, тряска затухает.
            var delay = TimeSpan.FromMilliseconds(110);
            if (error)
            {
                var shake = new DoubleAnimationUsingKeyFrames { BeginTime = delay, Duration = TimeSpan.FromMilliseconds(300) };
                double[] xs = { 0, -4, 4, -3, 2, 0 };
                for (int i = 0; i < xs.Length; i++)
                    shake.KeyFrames.Add(new EasingDoubleKeyFrame(xs[i], KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(i * 60)),
                        new SineEase { EasingMode = EasingMode.EaseInOut }));
                tr.BeginAnimation(TranslateTransform.XProperty, shake);
            }
            else if (success)
            {
                var pop = new DoubleAnimationUsingKeyFrames { BeginTime = delay, Duration = TimeSpan.FromMilliseconds(420) };
                pop.KeyFrames.Add(new EasingDoubleKeyFrame(1, KeyTime.FromTimeSpan(TimeSpan.Zero)));
                pop.KeyFrames.Add(new EasingDoubleKeyFrame(1.12, KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(190)), new SineEase { EasingMode = EasingMode.EaseOut }));
                pop.KeyFrames.Add(new EasingDoubleKeyFrame(1, KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(420)), new SineEase { EasingMode = EasingMode.EaseInOut }));
                sc.BeginAnimation(ScaleTransform.ScaleXProperty, pop);
                sc.BeginAnimation(ScaleTransform.ScaleYProperty, pop);
            }
        }

        /// <summary>Ошибка: явный тип или «Info» с заголовком вида «Не удалось…», «Ошибка…», «Нет …».</summary>
        private static bool IsErrorToast(Toast t) =>
            t.Kind == ToastKind.Error || (t.Kind == ToastKind.Info && FailTitle.IsMatch(t.Title ?? ""));

        private static Color TileColorOf(Brush b) => b is SolidColorBrush sb ? sb.Color : Color.FromRgb(0x0E, 0x0E, 0x10);

        /// <summary>Плитка значка плавно меняет цвет (фон и значок) — без резкого скачка.</summary>
        private Color? _tileFromBg, _tileFromFg;

        private void AnimateTile(Color bg, Color fg)
        {
            var from = _tileFromBg ?? TileColorOf(ToastIconBox.Background);
            var bgBrush = new SolidColorBrush(from);
            ToastIconBox.Background = bgBrush;
            var fgFrom = _tileFromFg ?? TileColorOf(ToastIcon.Foreground);
            _tileFromBg = _tileFromFg = null;
            var fgBrush = new SolidColorBrush(fgFrom);
            ToastIcon.Foreground = fgBrush;
            var dur = TimeSpan.FromMilliseconds(from == bg ? 1 : 280);
            var ease = new CubicEase { EasingMode = EasingMode.EaseOut };
            bgBrush.BeginAnimation(SolidColorBrush.ColorProperty, new ColorAnimation(from, bg, dur) { BeginTime = TimeSpan.FromMilliseconds(60), EasingFunction = ease });
            fgBrush.BeginAnimation(SolidColorBrush.ColorProperty, new ColorAnimation(fgFrom, fg, dur) { BeginTime = TimeSpan.FromMilliseconds(60), EasingFunction = ease });
        }

        private static Geometry ProgressArc(double progress, double cx, double cy, double radius)
        {
            if (progress <= 0) return Geometry.Empty;
            progress = Math.Min(progress, 0.9999);
            double angle = progress * Math.PI * 2;
            var start = new Point(cx, cy - radius);
            var end = new Point(cx + radius * Math.Sin(angle), cy - radius * Math.Cos(angle));
            var figure = new PathFigure { StartPoint = start, IsClosed = false };
            figure.Segments.Add(new ArcSegment(end, new Size(radius, radius), 0, progress > 0.5, SweepDirection.Clockwise, true));
            return new PathGeometry(new[] { figure });
        }

        private void OnTimerCancel(object sender, RoutedEventArgs e)
        {
            CancelIslandTimer();
            e.Handled = true;
        }

        /// <summary>Отмена таймера из чёлки (кнопка «×» или правый клик по таймеру). Таймера может не быть — тогда ничего не делаем.</summary>
        private void CancelIslandTimer()
        {
            if (AppHost.Timer == null) return;
            AppHost.Timer.Reset();
            ToastBus.Show(new Toast { Title = "Таймер отменён", Icon = Icons.Timer, Duration = TimeSpan.FromSeconds(2) });
        }

        private void RefreshSteamDownload()
        {
            if (_downloadPollInProgress) return;
            _downloadPollInProgress = true;
            _ = RefreshDownloadsAsync();
        }

        private async Task RefreshDownloadsAsync()
        {
            try
            {
                var result = await Task.Run(() =>
                {
                    var steam = SteamDownloadService.ReadCurrent();
                    // сведения об игре из живой сводки Steam — тоже здесь, в фоне (AppInfo читает файлы и обложку)
                    var steamOverview = SteamClientApi.Last;
                    var steamInfo = steamOverview is { AppId: not 0 } ? SteamDownloadService.AppInfo(steamOverview.AppId) : default;
                    var steamCompleted = new List<SteamDownload>();
                    while (SteamDownloadService.TakeCompleted() is { } completed) steamCompleted.Add(completed);
                    var steamPaused = new List<SteamDownload>();
                    while (SteamDownloadService.TakePaused() is { } paused) steamPaused.Add(paused);
                    // история браузеров (SQLite) тяжелее — читаем её не чаще раза в 2 с, Steam — каждые 0,5 с
                    BrowserDownloadSnapshot browser;
                    if (DateTime.Now - _browserReadAt >= TimeSpan.FromSeconds(2) || _browserLast == null)
                    {
                        browser = BrowserDownloadService.ReadSnapshot();
                        _browserLast = browser;
                        _browserReadAt = DateTime.Now;
                    }
                    else browser = new BrowserDownloadSnapshot { Active = _browserLast.Active }; // завершённые уже показаны
                    // загрузки браузера по недокачанным файлам в папке «Загрузки» — работают, даже если историю браузера прочитать не вышло
                    var partials = PartialDownloadService.Scan();
                    var partialDone = new List<FinishedDownload>();
                    while (PartialDownloadService.TakeFinished() is { } f) partialDone.Add(f);
                    return (steam, steamCompleted, steamPaused, browser, partials, partialDone, steamOverview, steamInfo);
                });

                foreach (var completed in result.steamCompleted)
                {
                    // свёрнутая чёлка показывает «Установлена» прямо в пилюле загрузки (кольцо зеленеет, кнопка папки)
                    if (CanShowDownloadPill())
                    {
                        ShowDownloadDone(new DownloadState(completed.Name, "Steam", 1, null, null, completed.Icon, 0, completed.Total, true, completed.FolderPath));
                        continue;
                    }
                    ToastBus.Show(new Toast
                    {
                        Kind = ToastKind.Success,
                        Title = "Загружено в Steam",
                        Subtitle = completed.Name,
                        Image = completed.Icon, RoundImage = true,
                        FolderPath = completed.FolderPath,
                        Icon = Icons.Check,
                        Important = true,
                        Duration = TimeSpan.FromSeconds(8) // чтобы успеть заметить и нажать «папку»
                    });
                }

                // завершённые по файлам — если история браузера уже не сообщила о том же файле
                foreach (var done in result.partialDone)
                {
                    if (result.browser.Completed.Any(c => string.Equals(c.FileName, done.Name, StringComparison.OrdinalIgnoreCase))) continue;
                    if (_recentDone.TryGetValue(done.Name, out var doneAt) && DateTime.Now - doneAt < TimeSpan.FromMinutes(1)) continue;
                    _recentDone[done.Name] = DateTime.Now;
                    ToastBus.Show(new Toast
                    {
                        Kind = ToastKind.Success, Title = "Загрузка завершена", Subtitle = done.Browser + " · " + done.Name,
                        Icon = Icons.Check, FolderPath = done.Folder, Important = true, Duration = TimeSpan.FromSeconds(7)
                    });
                }
                foreach (var completed in result.browser.Completed)
                {
                    // о том же файле уже сообщили по временному файлу (история браузера пишется позже)
                    bool shown = _recentDone.TryGetValue(completed.FileName ?? "", out var shownAt) && DateTime.Now - shownAt < TimeSpan.FromMinutes(1);
                    _recentDone[completed.FileName ?? ""] = DateTime.Now;
                    if (shown) continue;
                    if (CanShowDownloadPill())
                    {
                        ShowDownloadDone(new DownloadState(completed.FileName, completed.Browser, 1, null, null, null, 0, completed.TotalBytes, true,
                            Services.PartialDownloadService.Folders().FirstOrDefault(), IsFile: true));
                        continue;
                    }
                    ToastBus.Show(new Toast
                    {
                        Kind = ToastKind.Success,
                        Title = "Загрузка завершена",
                        Subtitle = completed.Browser + " · " + completed.FileName,
                        Icon = Icons.Check,
                        FolderPath = Services.PartialDownloadService.Folders().FirstOrDefault(),
                        Important = true,
                        Duration = TimeSpan.FromSeconds(7)
                    });
                }

                foreach (var paused in result.steamPaused)
                    ToastBus.Show(new Toast
                    {
                        Kind = ToastKind.Info, Warning = true,
                        Title = "Загрузка приостановлена",
                        Subtitle = paused.Name + " · " + paused.ProgressText,
                        Image = paused.Icon, RoundImage = true,
                        FolderPath = paused.FolderPath,
                        Icon = Icons.Bolt,
                        Important = true,
                        Duration = TimeSpan.FromSeconds(4)
                    });

                // Идущая загрузка живёт в самой чёлке (как музыка или таймер), а не всплывашками каждые 2 секунды
                // «Точная скорость Steam»: загрузку Steam показываем ТОЛЬКО по сводке самого Steam (живая подписка),
                // свой подсчёт по логу не используется. Лог Steam нужен лишь для «Загружено» и «Приостановлено».
                var steam = AppSettings.Current.SteamExactSpeed ? FromOverview(result.steamOverview, result.steamInfo) : result.steam;
                // для решения «перезапустить Steam с ключом» загрузку видим и по логу Steam: без ключа сводки ещё нет
                SteamClientApi.DownloadActive = steam != null || result.steam is { IsPaused: false };
                var download = result.browser.Active.FirstOrDefault();
                if (steam is { IsPaused: false })
                    SetDownload(AppSettings.Current.SteamExactSpeed
                        ? new DownloadState(steam.Name, steam.Phase ?? "Steam", steam.Progress, SteamSpeed(steam.BytesPerSecond), SteamEta(steam.Remaining), steam.Icon, steam.Got, steam.Total)
                        : new DownloadState(steam.Name, "Steam", steam.Progress, steam.SpeedText, steam.EtaText, steam.Icon, steam.Got, steam.Total));
                else if (download != null)
                {
                    // скорость из истории браузера рваная — если есть недокачанный файл, берём его скорость (по росту файла)
                    var firstPartial = result.partials.FirstOrDefault();
                    var speed = firstPartial != null && firstPartial.BytesPerSecond > 0 ? firstPartial.SpeedText : download.SpeedText;
                    SetDownload(new DownloadState(download.FileName, download.Browser, download.Progress, speed, download.EtaText, null, download.ReceivedBytes, download.TotalBytes, IsFile: true));
                }
                else if (result.partials.FirstOrDefault() is { } part)
                    SetDownload(new DownloadState(part.Name, part.Browser, null, part.SpeedText, null, null, part.Bytes, IsFile: true)); // размер неизвестен — «крутилка» и сколько скачано
                else SetDownload(null);
            }
            catch (Exception ex) { App.Trace("ошибка отслеживания загрузок: " + ex.Message); }
            finally { _downloadPollInProgress = false; }
        }

        /// <summary>
        /// Сводка Steam → загрузка для чёлки, один в один как на странице загрузок Steam:
        /// пока качаются данные — «Загрузка данных X / Y», скорость сети и остаток от Steam; потом — «Установка файлов».
        /// </summary>
        // info — название/обложка/папка игры, посчитанные в фоне (AppInfo читает файлы и декодирует обложку)
        private static SteamDownload FromOverview(SteamClientApi.Overview o, (string Name, ImageSource Icon, string Folder) info)
        {
            if (o == null || o.AppId == 0 || o.Paused) return null;
            if (string.Equals(o.State, "None", StringComparison.OrdinalIgnoreCase) || string.Equals(o.State, "Stopping", StringComparison.OrdinalIgnoreCase)) return null;
            // «X из Y» — как на странице загрузок Steam: всегда этап загрузки данных (progress[2])
            long got = o.Downloaded, total = o.ToDownload;
            // процент — общий процент самого Steam
            double progress = o.OverallPercent > 0 ? Math.Clamp(o.OverallPercent / 100.0, 0, 1)
                : total > 0 ? Math.Clamp((double)got / total, 0, 1) : 0;
            return new SteamDownload
            {
                AppId = o.AppId, Name = info.Name, Icon = info.Icon, FolderPath = info.Folder,
                Progress = progress, Got = got, Total = total,
                BytesPerSecond = o.NetworkBytesPerSecond > 0 ? o.NetworkBytesPerSecond : 0,
                Remaining = o.SecondsRemaining > 0 ? TimeSpan.FromSeconds(o.SecondsRemaining) : (TimeSpan?)null,
                Phase = SteamPhase(o.State)
            };
        }

        /// <summary>Этап загрузки по-русски, как в Steam.</summary>
        private static string SteamPhase(string state) => (state ?? "").ToLowerInvariant() switch
        {
            var x when x.Contains("download") => "Загрузка",
            var x when x.Contains("install") || x.Contains("commit") => "Установка",
            var x when x.Contains("verif") || x.Contains("valid") => "Проверка файлов",
            var x when x.Contains("stag") => "Распаковка",
            var x when x.Contains("start") || x.Contains("prealloc") || x.Contains("reconfig") => "Подготовка",
            _ => "Steam"
        };

        /// <summary>Скорость как в Steam: мегабайт = 1 000 000 байт, один знак после запятой («8,3 МБ/с»).</summary>
        private static string SteamSpeed(double bytesPerSecond) => bytesPerSecond <= 0 ? ""
            : bytesPerSecond >= 1_000_000 ? (bytesPerSecond / 1_000_000).ToString("0.0", System.Globalization.CultureInfo.CurrentCulture) + " МБ/с"
            : Math.Max(1, bytesPerSecond / 1000).ToString("0", System.Globalization.CultureInfo.CurrentCulture) + " КБ/с";

        /// <summary>Остаток как в Steam: 1:16 или 1:02:03.</summary>
        private static string SteamEta(TimeSpan? t) => t is not TimeSpan v ? null
            : v.TotalHours >= 1 ? ((int)v.TotalHours) + ":" + v.Minutes.ToString("00") + ":" + v.Seconds.ToString("00")
            : v.Minutes + ":" + v.Seconds.ToString("00");

        private bool _steamLiveShown;
        private DateTime _lastShownLog;

        // сведения об игре из Steam для живой сводки: кэш окна, обновляется в фоне
        private (int AppId, (string Name, ImageSource Icon, string Folder) Info, DateTime At)? _steamInfo;
        private bool _steamInfoBusy;

        /// <summary>Читает сведения об игре на пуле потоков, потом возвращает результат в UI и заново применяет последнюю сводку.</summary>
        private async Task LoadSteamInfoAsync(int appId)
        {
            if (_steamInfoBusy) return; // уже считаем — следующая сводка придёт сама
            _steamInfoBusy = true;
            try
            {
                var info = await Task.Run(() => SteamDownloadService.AppInfo(appId));
                _steamInfo = (appId, info, DateTime.Now);
            }
            catch (Exception ex) { App.Trace("сведения об игре Steam: " + ex.Message); }
            finally { _steamInfoBusy = false; }
            if (SteamClientApi.Last is { } last && last.AppId == appId) OnSteamOverview(last);
        }

        /// <summary>Живая сводка от Steam — сразу в чёлку, без ожидания таймера.</summary>
        private void OnSteamOverview(SteamClientApi.Overview o)
        {
            if (!AppSettings.Current.SteamExactSpeed || _dlDone != null) return;
            // сведения об игре нет в кэше окна (или обложка ещё не появилась — перечитаем, как и сервис, раз в 5 с) —
            // считаем в фоне и вернёмся сюда сами, а UI-поток сейчас не трогаем
            if (o != null && o.AppId != 0 && (_steamInfo is not { } cached || cached.AppId != o.AppId
                || (cached.Info.Icon == null && DateTime.Now - cached.At > TimeSpan.FromSeconds(5))))
            {
                _ = LoadSteamInfoAsync(o.AppId);
                return;
            }
            var s = FromOverview(o, _steamInfo is { } ready && o != null && ready.AppId == o.AppId ? ready.Info : default);
            if (s == null)
            {
                if (_steamLiveShown) { _steamLiveShown = false; RefreshSteamDownload(); } // загрузка Steam закончилась — пусть решит общий опрос
                return;
            }
            _steamLiveShown = true;
            var state = new DownloadState(s.Name, s.Phase ?? "Steam", s.Progress, SteamSpeed(s.BytesPerSecond), SteamEta(s.Remaining), s.Icon, s.Got, s.Total);
            SetDownload(state);
            if (DateTime.Now - _lastShownLog >= TimeSpan.FromSeconds(1))
            {
                _lastShownLog = DateTime.Now;
                Diag.Write("показано: «" + state.Name + "» " + (state.Progress is double p ? (int)Math.Floor(p * 100) + "\u00A0%" : "—")
                    + " · " + DlSpeed.Text + DlSub.Text);
            }
        }

        /// <summary>Текущая загрузка для пилюли: название, источник, доля 0..1 (null — размер неизвестен), скорость, остаток, обложка.</summary>
        private readonly Dictionary<string, DateTime> _recentDone = new(StringComparer.OrdinalIgnoreCase);
        private BrowserDownloadSnapshot _browserLast;
        private DateTime _browserReadAt = DateTime.MinValue;

        private sealed record DownloadState(string Name, string Source, double? Progress, string Speed, string Eta, ImageSource Art,
            long Got = 0, long Total = 0, bool Done = false, string Folder = null, bool IsFile = false);
        private DownloadState _download;
        private double _dlShown;      // плавно догоняет настоящий прогресс
        private double _dlSpin;       // вращение «неизвестного» прогресса
        private DownloadState _dlDone; // «Установлена» держится в пилюле 8 с
        private readonly DispatcherTimer _dlDoneTimer = new() { Interval = TimeSpan.FromSeconds(8) };
        private bool _dlArrowPulse;
        private static readonly Color DlWhite = Color.FromRgb(0xEC, 0xEC, 0xF1), DlGreen = Color.FromRgb(0x4A, 0xDE, 0x80);

        /// <summary>Пилюля загрузки видна, только когда чёлка свёрнута и не занята музыкой или таймером.</summary>
        private bool CanShowDownloadPill()
        {
            if (State != IslandState.Collapsed) return false;
            var m = AppHost.Media?.Current;
            bool media = AppSettings.Current.MediaEnabled && m != null && m.HasSession && m.IsPlaying && !string.IsNullOrEmpty(m.Title);
            bool timer = AppHost.Timer != null && (AppHost.Timer.Running || AppHost.Timer.Paused);
            return !media && !timer;
        }

        private void ShowDownloadDone(DownloadState d)
        {
            _dlDone = d;
            _dlDoneTimer.Stop();
            _dlDoneTimer.Start();
            SetDownload(d);
        }

        private void ClearDownloadDone()
        {
            _dlDoneTimer.Stop();
            if (_dlDone == null) return;
            _dlDone = null;
            SetDownload(null);
            RefreshSteamDownload(); // если качается что-то ещё — вернётся на следующем опросе
        }

        private void OnDownloadFolder(object sender, RoutedEventArgs e)
        {
            e.Handled = true;
            var folder = _download?.Folder;
            try
            {
                if (!string.IsNullOrWhiteSpace(folder) && Directory.Exists(folder))
                    Isle.Services.SystemControls.Start(new System.Diagnostics.ProcessStartInfo(folder) { UseShellExecute = true });
            }
            catch (Exception ex) { App.Trace("не удалось открыть папку: " + ex.Message); }
            ClearDownloadDone(); // клик — открыть папку и свернуть пилюлю
        }

        private static (double div, string unit) SizeUnit(double v) =>
            v >= 1073741824 ? (1073741824d, "ГБ") : v >= 1048576 ? (1048576d, "МБ") : (1024d, "КБ");

        private static string SizeText(double v)
        {
            var (div, unit) = SizeUnit(v);
            return (v / div).ToString("0.#", System.Globalization.CultureInfo.CurrentCulture) + " " + unit;
        }

        /// <summary>«5,1 из 12,4 ГБ» — обе цифры в единицах полного размера.</summary>
        private static string SizePair(long got, long total)
        {
            var (div, unit) = SizeUnit(total);
            var c = System.Globalization.CultureInfo.CurrentCulture;
            return (got / div).ToString("0.#", c) + " из " + (total / div).ToString("0.#", c) + " " + unit;
        }

        private void SetDownload(DownloadState d)
        {
            // пока висит «Установлена» — новые опросы её не перебивают
            if (_dlDone != null && !ReferenceEquals(d, _dlDone)) d = _dlDone;
            bool had = _download != null;
            bool wasDone = _download?.Done == true;
            _download = d;
            // пока идёт загрузка — частые обновления (скорость, остаток); в простое — редкие, новости придут по событиям
            var interval = d != null && !d.Done ? TimeSpan.FromMilliseconds(500) : TimeSpan.FromSeconds(8); // скорость и остаток — дважды в секунду
            if (_steamTimer.Interval != interval) _steamTimer.Interval = interval;
            if (d == null)
            {
                MediaDownload.Visibility = Visibility.Collapsed;
                PulseDownloadArrow(false);
                if (had && State == IslandState.Collapsed) ShowCollapsedContent(false);
                return;
            }
            if (!had || wasDone) _dlShown = 0;
            DlName.Text = d.Name;
            DlArt.Source = d.Art;
            UpdateDownloadBadge(d);

            if (d.Done)
            {
                DlSpeed.Text = "";
                DlArrow.Visibility = Visibility.Collapsed;
                PulseDownloadArrow(false);
                DlSub.Text = (d.Source == "Steam" ? "Установлена" : "Загружено") + (d.Total > 0 ? " · " + SizeText(d.Total) : "");
                DlPercent.Visibility = Visibility.Collapsed;
                DlDonePanel.Visibility = Visibility.Visible;
                DlFolderButton.Visibility = !string.IsNullOrWhiteSpace(d.Folder) ? Visibility.Visible : Visibility.Collapsed;
                MediaDownload.Text = "✓";
                if (!wasDone) PlayDownloadDone();
            }
            else
            {
                if (wasDone) DlRing.Stroke = new SolidColorBrush(DlWhite);
                DlDonePanel.Visibility = Visibility.Collapsed;
                string speed = d.Speed ?? "";
                DlSpeed.Text = speed;
                DlArrow.Visibility = speed.Length > 0 ? Visibility.Visible : Visibility.Collapsed;
                PulseDownloadArrow(speed.Length > 0);
                var rest = new List<string>();
                if (speed.Length == 0) rest.Add(d.Source);
                if (d.Total > 0) rest.Add(SizePair(Math.Min(d.Got, d.Total), d.Total));
                else if (d.Got > 0) rest.Add(SizeText(d.Got));
                if (!string.IsNullOrEmpty(d.Eta)) rest.Add("осталось " + d.Eta.TrimStart('~'));
                DlSub.Text = rest.Count == 0 ? "" : (speed.Length > 0 ? " · " : "") + string.Join(" · ", rest);
                string pct = d.Progress.HasValue ? (int)Math.Floor(Math.Clamp(d.Progress.Value, 0, 1) * 100) + "\u00A0%" : "";
                DlPercent.Text = pct;
                DlPercent.Visibility = pct.Length > 0 ? Visibility.Visible : Visibility.Collapsed;
                MediaDownload.Text = "↓ " + (pct.Length > 0 ? pct : "…");
            }
            if (State == IslandState.Collapsed) ShowCollapsedContent(had);
        }

        private string _dlBadgeKey = "";     // какой значок сейчас показан (для анимации смены)
        private string _dlThumbPath;         // для какого файла запрошена миниатюра
        private ImageSource _dlThumbImg;     // готовая миниатюра

        /// <summary>
        /// Значок в кольце: у браузерной загрузки — плашка типа файла (после завершения у картинки — её миниатюра),
        /// стрелка — пока имя неизвестно; у Steam остаётся обложка.
        /// </summary>
        private void UpdateDownloadBadge(DownloadState d)
        {
            var badge = d.Art == null && d.IsFile ? Helpers.FileBadge.ForName(d.Name) : null;
            if (badge == null)
            {
                DlBadge.Visibility = Visibility.Collapsed;
                DlIcon.Visibility = d.Art == null ? Visibility.Visible : Visibility.Collapsed;
                _dlBadgeKey = d.Art != null ? "steam" : "";
                return;
            }
            DlIcon.Visibility = Visibility.Collapsed;
            string key = Helpers.FileBadge.KeyOf(d.Name);
            string path = null;
            if (!d.Done) { _dlThumbPath = null; _dlThumbImg = null; }
            else if (Helpers.FileBadge.HasThumbnail(d.Name) && !string.IsNullOrWhiteSpace(d.Folder))
            {
                try { path = System.IO.Path.Combine(d.Folder, d.Name); } catch { path = null; }
            }
            // миниатюра уже загружена для этого файла — просто вернуть её (SetDownload сбросил DlArt)
            if (path != null && _dlThumbImg != null && string.Equals(_dlThumbPath, path, StringComparison.OrdinalIgnoreCase))
            {
                DlArt.Source = _dlThumbImg;
                DlBadge.Visibility = Visibility.Collapsed;
                _dlBadgeKey = key;
                return;
            }
            DlBadge.Source = badge;
            DlBadge.Visibility = Visibility.Visible;
            if (_dlBadgeKey != key) PopIn(DlBadge);
            _dlBadgeKey = key;

            // завершённая картинка — миниатюра самого файла (в фоне, безопасно)
            if (path != null && !string.Equals(_dlThumbPath, path, StringComparison.OrdinalIgnoreCase))
            {
                _dlThumbPath = path;
                _dlThumbImg = null;
                _ = LoadDownloadThumb(path);
            }
        }

        private async Task LoadDownloadThumb(string path)
        {
            ImageSource thumb = null;
            // файл мог ещё дописываться / переименовываться — пробуем несколько раз
            for (int i = 0; i < 4 && thumb == null; i++)
            {
                thumb = await Helpers.FileBadge.LoadThumbAsync(path);
                if (thumb == null) await Task.Delay(700);
            }
            if (thumb == null) { _dlThumbPath = null; return; }
            // за это время показ мог смениться
            if (_download == null || !_download.Done || !string.Equals(_dlThumbPath, path, StringComparison.OrdinalIgnoreCase)) return;
            _dlThumbImg = thumb;
            DlArt.Source = thumb;
            DlBadge.Visibility = Visibility.Collapsed;
            PopIn(DlArt);
        }

        /// <summary>Короткое появление: прозрачность 0→1 и масштаб 0,85→1 за ~180 мс.</summary>
        private static void PopIn(Image img)
        {
            var dur = TimeSpan.FromMilliseconds(180);
            var ease = new QuadraticEase { EasingMode = EasingMode.EaseOut };
            img.BeginAnimation(OpacityProperty, new DoubleAnimation(0, 1, dur));
            if (img.RenderTransform is ScaleTransform st)
            {
                st.BeginAnimation(ScaleTransform.ScaleXProperty, new DoubleAnimation(0.85, 1, dur) { EasingFunction = ease });
                st.BeginAnimation(ScaleTransform.ScaleYProperty, new DoubleAnimation(0.85, 1, dur) { EasingFunction = ease });
            }
        }

        /// <summary>Стрелка у скорости «дышит», пока идёт загрузка.</summary>
        private void PulseDownloadArrow(bool on)
        {
            if (on == _dlArrowPulse) return;
            _dlArrowPulse = on;
            DlArrow.BeginAnimation(OpacityProperty, on
                ? new DoubleAnimation(1, 0.35, TimeSpan.FromMilliseconds(800)) { AutoReverse = true, RepeatBehavior = RepeatBehavior.Forever, EasingFunction = new SineEase { EasingMode = EasingMode.EaseInOut } }
                : null);
        }

        /// <summary>Загрузка завершена: кольцо зеленеет, рисуется галочка, справа выезжает кнопка папки.</summary>
        private void PlayDownloadDone()
        {
            var ease = new QuinticEase { EasingMode = EasingMode.EaseOut };
            var ring = new SolidColorBrush(DlWhite);
            DlRing.Stroke = ring;
            ring.BeginAnimation(SolidColorBrush.ColorProperty, new ColorAnimation(DlGreen, TimeSpan.FromMilliseconds(300)));

            const double checkLen = 11; // длина галочки в толщинах штриха (≈ 27 px / 2,5)
            DlCheck.StrokeDashArray = new DoubleCollection { checkLen, checkLen };
            DlCheck.BeginAnimation(System.Windows.Shapes.Shape.StrokeDashOffsetProperty,
                new DoubleAnimation(checkLen, 0, TimeSpan.FromMilliseconds(500)) { BeginTime = TimeSpan.FromMilliseconds(150), EasingFunction = ease });

            DlFolderShift.BeginAnimation(TranslateTransform.XProperty, new DoubleAnimation(16, 0, TimeSpan.FromMilliseconds(300)) { EasingFunction = ease });
            DlFolderButton.BeginAnimation(OpacityProperty, new DoubleAnimation(0, 1, TimeSpan.FromMilliseconds(300)));
        }

        /// <summary>Кольцо прогресса загрузки: плавно догоняет реальное значение; без размера — крутится.</summary>
        private void AnimateDownloadRing(double dt)
        {
            if (_download == null || DownloadRow.Visibility != Visibility.Visible) return;
            if (_download.Progress is double target)
            {
                double before = _dlShown;
                _dlShown += (Math.Clamp(target, 0, 1) - _dlShown) * Math.Min(1, dt * 4);
                if (Math.Abs(_dlShown - before) > 0.0005 || DlRing.Data == null)
                {
                    DlRing.RenderTransform = null;
                    DlRing.Data = ProgressArc(Math.Max(0.01, _dlShown), 19, 19, 17.75);
                }
            }
            else
            {
                _dlSpin = (_dlSpin + dt * 300) % 360;
                if (DlRing.RenderTransform is not RotateTransform rt) DlRing.RenderTransform = rt = new RotateTransform(0, 19, 19);
                rt.Angle = _dlSpin;
                if (DlRing.Tag as string != "spin") { DlRing.Data = ProgressArc(0.28, 19, 19, 17.75); DlRing.Tag = "spin"; }
                return;
            }
            DlRing.Tag = null;
        }

        private string _lastWeatherAlert;

        // ===================== OLED-режим =====================

        public void ApplyOledMode()
        {
            if (AppSettings.Current.OledMode) ScheduleOledHide(TimeSpan.FromSeconds(3));
            else OledReveal(false);
        }

        private void ScheduleOledHide(TimeSpan? after = null)
        {
            if (!AppSettings.Current.OledMode) return;
            _oledHide.Stop();
            _oledHide.Interval = after ?? TimeSpan.FromSeconds(Math.Max(2, AppSettings.Current.OledRevealSeconds));
            _oledHide.Start();
        }

        private void TryOledHide()
        {
            if (!AppSettings.Current.OledMode) return;
            // курсор стоит у верхнего края — не прячем: чёлка тут же выезжала бы обратно и мигала
            if (State != IslandState.Collapsed || Island.IsMouseOver || CursorAtTopEdge(out _)) { ScheduleOledHide(); return; }
            _oledHidden = true;
            var to = -(Island.ActualHeight + 40);
            SlideT.BeginAnimation(TranslateTransform.YProperty, new DoubleAnimation(to, TimeSpan.FromMilliseconds(320)) { EasingFunction = new CubicEase { EasingMode = EasingMode.EaseIn } });
            EdgeStrip.Visibility = Visibility.Visible;
        }

        /// <summary>Показать чёлку (в OLED-режиме — на N секунд).</summary>
        public void OledReveal(bool scheduleHide = true)
        {
            bool wasHidden = _oledHidden;
            if (_oledHidden || SlideT.Y < 0)
            {
                _oledHidden = false;
                SlideT.BeginAnimation(TranslateTransform.YProperty, new DoubleAnimation(0, TimeSpan.FromMilliseconds(360)) { EasingFunction = new BackEase { Amplitude = 0.3, EasingMode = EasingMode.EaseOut } });
            }
            EdgeStrip.Visibility = Visibility.Collapsed;
            if (wasHidden) KeepOnTop(); // пока была спрятана, её не поднимали
            if (scheduleHide) ScheduleOledHide();
        }

        private void ApplyVisibility()
        {
            bool hide = _fullscreenHidden && !_fullscreenPeek && State != IslandState.Expanded;
            Scaler.Visibility = hide ? Visibility.Hidden : Visibility.Visible;
            // Полоса у края остаётся: навёл курсор наверх — остров выглянет даже поверх полноэкранного окна.
            if (hide) EdgeStrip.Visibility = Visibility.Visible;
            else if (!_oledHidden) EdgeStrip.Visibility = Visibility.Collapsed;
        }

        private void PeekOverFullscreen()
        {
            _peekForToast = false; // выглянул по наведению на край — держим, как обычно
            _fullscreenPeek = true;
            ApplyVisibility();
            KeepOnTop();
            _peekTimer.Stop();
            _peekTimer.Interval = TimeSpan.FromSeconds(Math.Max(3, AppSettings.Current.OledRevealSeconds));
            _peekTimer.Start();
        }

        private DateTime _tipUntil;

        /// <summary>Чёлка над полосой режима выреза.</summary>
        public void KeepIslandOnTop() => KeepOnTop();

        [System.Runtime.InteropServices.DllImport("user32.dll")] private static extern bool IsWindowVisible(IntPtr h);
        [System.Runtime.InteropServices.DllImport("user32.dll")] private static extern IntPtr GetWindow(IntPtr h, uint cmd);
        [System.Runtime.InteropServices.DllImport("dwmapi.dll")] private static extern int DwmGetWindowAttribute(IntPtr h, int attr, out int value, int size);
        private string _coverLogged;

        /// <summary>Над чёлкой есть видимое чужое окно, которое её закрывает.</summary>
        private bool CoveredByOther()
        {
            try
            {
                var tl = Island.PointToScreen(new Point(0, 0));
                var br = Island.PointToScreen(new Point(Island.ActualWidth, Island.ActualHeight));
                int guard = 0;
                for (var h = GetWindow(_hwnd, 3 /* GW_HWNDPREV */); h != IntPtr.Zero && guard++ < 200; h = GetWindow(h, 3))
                {
                    if (!IsWindowVisible(h) || !Win32.GetWindowRect(h, out var r)) continue;
                    if (r.Right <= tl.X || r.Left >= br.X || r.Bottom <= tl.Y || r.Top >= br.Y) continue;
                    if (DwmGetWindowAttribute(h, 14 /* DWMWA_CLOAKED */, out int cloaked, 4) == 0 && cloaked != 0) continue; // «видимо», но не на экране
                    if ((Win32.GetWindowLong(h, Win32.GWL_EXSTYLE) & 0x20 /* WS_EX_TRANSPARENT */) != 0) continue; // прозрачный слой (оверлей Discord, NVIDIA) — с ним не боремся
                    var who = Win32.ProcessNameOf(h);
                    if (who != _coverLogged) { _coverLogged = who; Journal.Debug("island", "чёлку закрыло окно «" + who + "» — поднимаю её обратно"); }
                    return true;
                }
                return false;
            }
            catch { return true; }
        }

        /// <summary>Все открытые всплывающие окна Isle (списки, меню, подсказки) — поверх чёлки. true — хоть одно открыто.</summary>
        private bool RaiseOurPopups()
        {
            bool any = false;
            try
            {
                foreach (PresentationSource ps in PresentationSource.CurrentSources)
                {
                    if (ps is not System.Windows.Interop.HwndSource hs || hs.IsDisposed || hs.Handle == _hwnd) continue;
                    if (hs.RootVisual?.GetType().Name != "PopupRoot" || !IsWindowVisible(hs.Handle)) continue;
                    SetWindowPos(hs.Handle, new IntPtr(-1), 0, 0, 0, 0, 0x0002 | 0x0001 | 0x0010 | 0x0200);
                    any = true;
                }
            }
            catch { }
            return any;
        }

        private void KeepOnTop()
        {
            if (_hwnd == IntPtr.Zero || !IsVisible) return;
            // открыта подсказка или выпадающий список — не поднимаем остров над ними, иначе они «уходят за чёлку»
            if (DateTime.Now < _tipUntil || _openMenus > 0 || CursorOverOurPopup()) return;
            // открыт выпадающий список, меню или подсказка Isle — поднимаем их над чёлкой, а не чёлку над ними
            // (раньше список звуковых выходов «проваливался» под панель, стоило увести курсор)
            if (RaiseOurPopups()) return;
            // Спрятанную чёлку поднимать незачем, а ту, над которой никого нет, — тоже: каждая перестановка окон заставляет
            // Windows заново собирать экран (поверх игры и видео это видно как мигание), а шла она раз в 2 секунды.
            if (_oledHidden || Scaler.Visibility != Visibility.Visible || !CoveredByOther()) return;
            // HWND_TOPMOST, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER
            SetWindowPos(_hwnd, new IntPtr(-1), 0, 0, 0, 0, 0x0002 | 0x0001 | 0x0010 | 0x0200);
        }

        [System.Runtime.InteropServices.DllImport("user32.dll")]
        private static extern bool SetWindowPos(IntPtr hWnd, IntPtr after, int x, int y, int cx, int cy, uint flags);

        /// <summary>Показать остров (вызывается при повторном запуске exe и из значка в трее).</summary>
        public void BringUp(string tab = null)
        {
            Visibility = Visibility.Visible;
            if (_fullscreenHidden) PeekOverFullscreen();
            KeepOnTop();
            Expand(tab);
        }

        // ===================== Таймеры =====================

        // Пилюля таймера в свёрнутой чёлке: кольцо прогресса слева, время справа. Обновляется не чаще раза в секунду:
        // ключ (секунды + флаги) не изменился — ничего не трогаем, ни строк, ни геометрии, ни анимаций.
        private static readonly SolidColorBrush TimerWarnBrush = MakeFrozen(Color.FromRgb(0xFF, 0x8A, 0x8A)); // светлее «Danger» — контраст на тёмной пилюле
        private static SolidColorBrush MakeFrozen(Color c) { var b = new SolidColorBrush(c); b.Freeze(); return b; }
        private (TimeSpan Value, bool Countdown, double Fraction)? _benchTimer; // стенд снимков: принудительное состояние
        private bool _timerDone;
        private DispatcherTimer _timerDoneTimer;
        private long _pillKey = -1;
        private bool _pillWarn, _pillPaused, _pillCountdown = true;

        private void UpdateTimerPill()
        {
            var t = AppHost.Timer;
            TimeSpan v; bool countdown, paused, running; double frac;
            if (_benchTimer is { } b) { v = b.Value; countdown = b.Countdown; paused = false; running = true; frac = b.Fraction; }
            else if (t != null) { v = t.Left; countdown = true; paused = t.Paused; running = t.Running; frac = t.Fraction; }
            else return;
            // обратный отсчёт округляем вверх (0:00 — только «Готово»), секундомер — вниз
            long secs = countdown ? (long)Math.Ceiling(v.TotalSeconds) : (long)v.TotalSeconds;
            bool done = _timerDone;
            bool warn = countdown && running && !paused && !done && secs > 0 && secs <= 10; // последние 10 секунд
            long key = secs * 16 + (paused ? 1 : 0) + (done ? 2 : 0) + (warn ? 4 : 0) + (countdown ? 8 : 0);
            if (key == _pillKey) return;
            _pillKey = key;

            string time = TimerService.Format(TimeSpan.FromSeconds(secs));
            MiniTimer.Text = done ? "Готово" : (paused ? "❚❚ " : "") + time;
            MediaTimer.Text = (paused ? "❚❚ " : "") + time;
            MiniTimer.MinWidth = 62; // фиксированная колонка: «×» не прыгает между «4:59», «Готово» и «1:02:05»

            if (countdown != _pillCountdown) { _pillCountdown = countdown; TimerLabel.Text = countdown ? "Таймер" : "Секундомер"; }
            // дуга: у таймера — сколько осталось, у секундомера — секунды текущей минуты; «Готово» — полное кольцо
            double f = done ? 1 : countdown ? frac : (secs % 60) / 60.0;
            f = Math.Min(Math.Max(f, 0), 0.9999);
            TimerArc.Visibility = f <= 0.001 ? Visibility.Collapsed : Visibility.Visible;
            double a = f * Math.PI * 2;
            TimerArcSeg.Point = new Point(12 + 11 * Math.Sin(a), 12 - 11 * Math.Cos(a)); // дуга — одна и та же, двигаем только конец
            TimerArcSeg.IsLargeArc = f > 0.5;
            TimerArc.Opacity = paused ? 0.5 : 1;

            if (warn != _pillWarn || paused != _pillPaused)
            {
                bool wasWarn = _pillWarn;
                _pillWarn = warn; _pillPaused = paused;
                if (warn)
                {
                    MiniTimer.Foreground = TimerWarnBrush; TimerArc.Stroke = TimerWarnBrush; TimerRingIcon.Foreground = TimerWarnBrush;
                    var pulse = new DoubleAnimation(1, 0.5, TimeSpan.FromMilliseconds(500)) { AutoReverse = true, RepeatBehavior = RepeatBehavior.Forever, EasingFunction = new SineEase() };
                    TimerRing.BeginAnimation(OpacityProperty, pulse);
                    MiniTimer.BeginAnimation(OpacityProperty, pulse);
                }
                else
                {
                    if (wasWarn)
                    {
                        TimerRing.BeginAnimation(OpacityProperty, null); MiniTimer.BeginAnimation(OpacityProperty, null);
                        TimerRing.Opacity = MiniTimer.Opacity = 1;
                        TimerArc.SetResourceReference(System.Windows.Shapes.Shape.StrokeProperty, "Accent");
                        TimerRingIcon.SetResourceReference(Helpers.Icon.ForegroundProperty, "Accent");
                    }
                    MiniTimer.SetResourceReference(TextBlock.ForegroundProperty, paused ? "Muted" : "Accent");
                }
            }
        }

        /// <summary>Время вышло: звонок и плашка «Время вышло» — как и раньше (AlarmService); в пилюле на пару секунд — «Готово».</summary>
        private void OnTimerFinished()
        {
            _timerDone = true;
            if (_timerDoneTimer == null)
            {
                _timerDoneTimer = new DispatcherTimer { Interval = TimeSpan.FromSeconds(2.5) };
                _timerDoneTimer.Tick += (_, __) =>
                {
                    _timerDoneTimer.Stop(); _timerDone = false;
                    UpdateTimerPill();
                    if (State == IslandState.Collapsed) ShowCollapsedContent(false);
                };
            }
            _timerDoneTimer.Stop(); _timerDoneTimer.Start();
            UpdateTimerPill();
        }

        /// <summary>
        /// Стенд снимков: принудительно показывает пилюлю таймера в свёрнутой чёлке (без настоящего таймера и звонка).
        /// <paramref name="remaining"/> — сколько осталось (обратный отсчёт) или сколько прошло (секундомер);
        /// <c>TimeSpan.Zero</c> с обратным отсчётом — кадр «Готово». Дуга считается от 5 минут. Сбросить: <see cref="BenchTimerPillClear"/>.
        /// </summary>
        public static void BenchTimerPill(TimeSpan remaining, bool countdown)
        {
            var w = AppHost.Window;
            if (w == null) return;
            w.Dispatcher.Invoke(() => w.ApplyBenchTimer(remaining, countdown));
        }

        public static void BenchTimerPillClear()
        {
            var w = AppHost.Window;
            w?.Dispatcher.Invoke(() => { w._benchTimer = null; w._timerDone = false; w._pillKey = -1; w.UpdateTimerPill(); if (w.State == IslandState.Collapsed) w.ShowCollapsedContent(false); });
        }

        private void ApplyBenchTimer(TimeSpan remaining, bool countdown)
        {
            if (State == IslandState.Expanded) Collapse();
            if (remaining < TimeSpan.Zero) remaining = TimeSpan.Zero;
            _benchTimer = (remaining, countdown, Math.Min(1, remaining.TotalSeconds / 300.0));
            _timerDone = countdown && remaining == TimeSpan.Zero;
            _pillKey = -1;
            _toastTimer.Stop(); _currentToast = null;
            State = IslandState.Collapsed;
            TimerCancel.Visibility = Visibility.Visible;
            UpdateTimerPill();
            ShowCollapsedContent(false);
        }


        private DateTime _clockTipDay;

        private void Clock()
        {
            var cs = AppSettings.Current;
            var nowDt = DateTime.Now;
            ClockText.Text = nowDt.ToString((cs.Use24h ? "HH:mm" : "h:mm") + (cs.ClockSeconds ? ":ss" : ""));
            // подсказка с датой — меняем только раз в сутки, а не каждую секунду
            if (_clockTipDay != nowDt.Date)
            {
                _clockTipDay = nowDt.Date;
                ClockText.ToolTip = nowDt.ToString("dddd, d MMMM", System.Globalization.CultureInfo.GetCultureInfo("ru-RU")) + " · клик — раскрыть";
            }
            ClockText.Visibility = cs.ShowClock ? Visibility.Visible : Visibility.Collapsed;
            if (AppHost.Timer != null)
            {
                UpdateTimerPill();
                TimerCancel.Visibility = AppHost.Timer.Running || AppHost.Timer.Paused || _benchTimer != null ? Visibility.Visible : Visibility.Collapsed;
            }
            // без секунд и без таймера секундный тик впустую будит процесс: тикаем раз в 5 с и точно к смене минуты
            bool fast = cs.ClockSeconds || AppHost.Timer != null && (AppHost.Timer.Running || AppHost.Timer.Paused) || _benchTimer != null;
            var wantInt = fast ? TimeSpan.FromSeconds(1) : TimeSpan.FromSeconds(Math.Clamp(60 - nowDt.Second + 0.05, 0.25, 5));
            if (_clock.Interval != wantInt) _clock.Interval = wantInt;
            var w = AppHost.Watchers;
            bool showBattery = w != null && w.HasBattery && w.BatteryPercent >= 0;
            BatteryMini.Visibility = showBattery ? Visibility.Visible : Visibility.Collapsed;
            if (showBattery) BatteryMini.Text = (w.Charging ? "⚡" : "") + w.BatteryPercent + "\u00A0%";
        }

        private Color AccentColor()
        {
            return Helpers.AccentPaint.Main(AppSettings.Current.AccentHex);
        }

        /// <summary>Самый «живой» цвет обложки — им светятся всплески музыки на краю.</summary>
        private static Color? DominantColor(System.Windows.Media.Imaging.BitmapSource cover)
        {
            if (cover == null) return null;
            try
            {
                var small = new System.Windows.Media.Imaging.TransformedBitmap(cover, new ScaleTransform(24.0 / cover.PixelWidth, 24.0 / cover.PixelHeight));
                var px = ScreenTools.Bgra(small, out int w, out int h);
                double r = 0, g = 0, b = 0, wsum = 0;
                for (int i = 0; i < px.Length; i += 4)
                {
                    double B = px[i], G = px[i + 1], R = px[i + 2];
                    double max = Math.Max(R, Math.Max(G, B)), min = Math.Min(R, Math.Min(G, B));
                    double sat = max <= 0 ? 0 : (max - min) / max;
                    double weight = sat * sat * (max / 255.0) + 0.05;
                    r += R * weight; g += G * weight; b += B * weight; wsum += weight;
                }
                if (wsum <= 0) return null;
                var c = Color.FromRgb((byte)(r / wsum), (byte)(g / wsum), (byte)(b / wsum));
                // слишком тёмный цвет на чёрном не видно — осветляем
                double lum = 0.2126 * c.R + 0.7152 * c.G + 0.0722 * c.B;
                if (lum < 110)
                {
                    double k = 110 / Math.Max(1, lum);
                    c = Color.FromRgb((byte)Math.Min(255, c.R * k), (byte)Math.Min(255, c.G * k), (byte)Math.Min(255, c.B * k));
                }
                return c;
            }
            catch { return null; }
        }

        private double _specIdle;
        // Оба визуализатора синхронно читают полосы в потоке интерфейса.
        private readonly float[] _frameBands = new float[SpectrumService.BandCount];
        private float[] ReadSpectrum() => AppHost.Spectrum.Running ? AppHost.Spectrum.Snapshot(_frameBands) : null;
        private double _frameDt = 1 / 30.0;
        private const double BarMax = 18;
        private Border[] _bars;
        private ScaleTransform[] _barScale;
        private double[] _barCur; // настоящая высота полосок; на экран отдаём, когда разница заметна

        private Border[] InitBars()
        {
            var bars = new[] { Bar0, Bar1, Bar2, Bar3, Bar4, Bar5 };
            _barScale = new ScaleTransform[bars.Length];
            _barCur = new double[bars.Length];
            for (int i = 0; i < bars.Length; i++)
            {
                double h = bars[i].Height;
                bars[i].Height = BarMax;
                bars[i].RenderTransformOrigin = new Point(0.5, 1);
                bars[i].RenderTransform = _barScale[i] = new ScaleTransform(1, h / BarMax);
                _barCur[i] = h;
            }
            return bars;
        }

        private double _pushTicks; // сколько секунд курсор упирается в верх над островом

        /// <summary>
        /// Курсор упёрся в самый верх экрана над островом и подержался там ~0,2 с — открываем панель.
        /// Это единственный способ открыть «наведением»: просто водить мышью по чёлке можно спокойно.
        /// </summary>
        private void CheckTopPush()
        {
            // пока открыта — «упор» считаем уже засчитанным: после сворачивания с клавиатуры курсор у края
            // не должен сразу открыть её снова, сначала уведи его от края
            if (State == IslandState.Expanded) { _pushTicks = 1; return; }
            if (_loadPeekAt != 0)
            {
                // чёлку только что вызвали посмотреть нагрузку: панель не открываем, пока курсор не уйдёт (400 мс — чёлка ещё выезжает)
                if (Environment.TickCount64 - _loadPeekAt < 400 || CursorNearIsland(14)) { _pushTicks = 0; return; }
                _loadPeekAt = 0;
            }
            if (!CursorAtTopEdge(out var p)) { _pushTicks = 0; return; }
            if (CursorOverRecButtons(p)) { _pushTicks = 0; return; } // тянется к кнопкам записи — не раскрываем
            if (_oledHidden) { RevealByCursor(); return; }
            if (!AppSettings.Current.ExpandOnHover) return; // выключено — открывается только кликом и клавишами
            double was = _pushTicks; _pushTicks += _frameDt;
            if (was < 0.2 && _pushTicks >= 0.2 && Scaler.Visibility == Visibility.Visible) { Journal.Info("island", "открыта: курсор у верхнего края"); Expand(null); }
        }

        private long _loadPeekAt; // когда спрятанную чёлку вызвали курсором в игре; 0 — не смотрим

        /// <summary>
        /// Спрятанную чёлку (OLED) вызвали курсором у верхнего края. В игре это «посмотреть нагрузку»: сама панель
        /// открывается кликом или повторным толчком в край — иначе через 0,2 с она закрыла бы и нагрузку, и игру.
        /// </summary>
        private void RevealByCursor()
        {
            OledReveal();
            if (State == IslandState.Collapsed && LoadRow.Visibility == Visibility.Visible) _loadPeekAt = Environment.TickCount64;
        }

        /// <summary>Курсор у самого верха экрана над островом (и чуть по бокам от него).</summary>
        private bool CursorAtTopEdge(out Win32.POINT p)
        {
            if (!Win32.GetCursorPos(out p)) return false;
            try
            {
                // чуть шире самой чёлки: в свёрнутом виде она узкая, по краю легко промахнуться
                var tl = Island.PointToScreen(new Point(-12, 0));
                var br = Island.PointToScreen(new Point(Island.ActualWidth + 12, Island.ActualHeight));
                var screenTop = PointToScreen(new Point(0, 0)).Y; // окно стоит у самого верха экрана
                return p.Y <= Math.Max(screenTop, tl.Y) + 1 && p.X >= tl.X && p.X <= br.X;
            }
            catch { return false; }
        }

        // ----- Акцентный цвет обложки на низе пилюли (режим музыки) -----
        private const double AccentMix = 0.30, AccentFadeSec = 0.45, AccentNoCoverSec = 4;
        private Color _accCur = Colors.Black, _accFrom = Colors.Black, _accTo = Colors.Black;
        private double _accT = 1, _accStrength, _accNoCover, _accMixNow;
        private bool _accHas;
        private System.Windows.Media.Imaging.BitmapSource _accCover;
        private LinearGradientBrush _accBrush;
        private Brush _outlineBase;
        private readonly SolidColorBrush _accentOutline = new();

        private void StepCoverAccent(double dt)
        {
            var cover = AppHost.Media?.Current?.Cover;
            if (!ReferenceEquals(cover, _accCover))
            {
                _accCover = cover;
                var c = DominantColor(cover); // уменьшение до 24×24 и взвешенное среднее — внутри
                if (c is Color cc)
                {
                    _accNoCover = 0;
                    _accFrom = _accHas ? _accCur : cc; _accTo = cc; _accT = _accHas ? 0 : 1; _accHas = true;
                }
            }
            if (cover == null) _accNoCover += dt; else _accNoCover = 0;
            bool noCoverLong = _accNoCover >= AccentNoCoverSec; // 4 с без обложки — возвращаем обычный цвет
            bool want = AppSettings.Current.CoverTint && _accHas && !noCoverLong && State == IslandState.Collapsed && MediaRow.Visibility == Visibility.Visible;
            if (!want && _accStrength <= 0) { if (noCoverLong) _accHas = false; return; }
            if (want && _accStrength == 1 && _accT == 1 && _accCur == _accTo) return;
            _accStrength = Math.Clamp(_accStrength + (want ? 1 : -1) * dt / AccentFadeSec, 0, 1);
            if (_accT < 1) { _accT = Math.Min(1, _accT + dt / AccentFadeSec); double k = _accT * _accT * (3 - 2 * _accT); _accCur = Lerp(_accFrom, _accTo, k); }
            else _accCur = _accTo;
            double s = _accStrength * _accStrength * (3 - 2 * _accStrength);
            _accMixNow = AccentMix * s;
            if (s <= 0.002)
            {
                if (CoverTint.Visibility != Visibility.Collapsed) { CoverTint.Visibility = Visibility.Collapsed; IslandOutline.Stroke = _outlineBase ?? IslandOutline.Stroke; }
                return;
            }
            _outlineBase ??= IslandOutline.Stroke;
            if (CoverTint.Visibility != Visibility.Visible) CoverTint.Visibility = Visibility.Visible;
            double a = AccentMix * s;
            byte alpha = (byte)Math.Round(255 * a);
            // вертикальный градиент: сверху чисто, к низу — акцент. Много опорных точек по плавной кривой (smootherstep),
            // иначе на тёмном фоне видна «ступенька» там, где начинается подкраска
            if (_accBrush == null)
            {
                _accBrush = new LinearGradientBrush { StartPoint = new Point(0, 0), EndPoint = new Point(0, 1) };
                for (int i = 0; i < TintStops; i++) _accBrush.GradientStops.Add(new GradientStop(Colors.Transparent, 0.1 + 0.9 * i / (TintStops - 1)));
                CoverTint.Background = _accBrush;
            }
            for (int i = 0; i < TintStops; i++)
            {
                double u = i / (double)(TintStops - 1);
                double k = u * u * u * (u * (u * 6 - 15) + 10);           // smootherstep: и начало, и конец без излома
                _accBrush.GradientStops[i].Color = Color.FromArgb((byte)Math.Round(alpha * k), _accCur.R, _accCur.G, _accCur.B);
            }
            // обводка острова тянется к тому же оттенку, что и край (иначе на стыке была бы ступенька цвета)
            double m = AccentMix * s;
            _accentOutline.Color = Color.FromRgb((byte)(0x23 + (_accCur.R - 0x23) * m), (byte)(0x23 + (_accCur.G - 0x23) * m), (byte)(0x2A + (_accCur.B - 0x2A) * m));
            if (IslandOutline.Stroke != _accentOutline) IslandOutline.Stroke = _accentOutline;
        }

        private const int TintStops = 8;

        private static Color Lerp(Color a, Color b, double k) => Color.FromRgb((byte)(a.R + (b.R - a.R) * k), (byte)(a.G + (b.G - a.G) * k), (byte)(a.B + (b.B - a.B) * k));

        // диагностика долгих кадров: какая часть Animate съела время (в журнал — только если кадр > 40 мс)
        private long _amT, _amT0; private string _amSlow;
        private void AnimMark(string part)
        {
            long n = System.Diagnostics.Stopwatch.GetTimestamp();
            double ms = (n - _amT) * 1000.0 / System.Diagnostics.Stopwatch.Frequency;
            if (ms > 8) _amSlow += part + " " + Math.Round(ms) + " мс; ";
            _amT = n;
        }

        private void Animate(double dt)
        {
            _amT = _amT0 = System.Diagnostics.Stopwatch.GetTimestamp(); _amSlow = null;
            try { AnimateCore(dt); }
            finally
            {
                double ms = (System.Diagnostics.Stopwatch.GetTimestamp() - _amT0) * 1000.0 / System.Diagnostics.Stopwatch.Frequency;
                if (ms > 40 && Journal.Verbose) Journal.Debug("frame", "долгий кадр острова " + Math.Round(ms) + " мс: " + (_amSlow ?? "без явного виновника"));
            }
        }

        private void AnimateCore(double dt)
        {
            _frameDt = dt;
            StepIslandSpring(_frameDt); AnimMark("пружина");
            FitLogTick();
            StepCoverAccent(_frameDt); AnimMark("цвет обложки");
            ShrinkRadius(_spInit ? _spH : -1); AnimMark("углы");
            CheckOutsideClick(); AnimMark("клик мимо");
            CheckTopPush(); AnimMark("толчок сверху");

            // спектр включаем только пока играет музыка и чёлка свёрнута
            var md = AppHost.Media?.Current;
            bool wantSpectrum = md != null && md.HasSession && md.IsPlaying && State != IslandState.Expanded && !_oledHidden && Scaler.Visibility == Visibility.Visible;
            if (wantSpectrum) { _specIdle = 0; if (!AppHost.Spectrum.Running) AppHost.Spectrum.Start(); else AppHost.Spectrum.Watchdog(); }
            else if (AppHost.Spectrum.Running && (_specIdle += _frameDt) > 2) AppHost.Spectrum.Stop();
            AnimMark("спектр");
            Edge.Active = State != IslandState.Expanded && !_oledHidden;
            Helpers.FrameClock.Hidden = _oledHidden; // спрятанный остров не рисуем — экономим процессор
            var idle = IdleTime(); AnimMark("простой");
            Edge.Away = idle > TimeSpan.FromMinutes(2);
            Edge.Raining = AppHost.Weather != null && (AppHost.Weather.Code >= 51 && AppHost.Weather.Code <= 67 || AppHost.Weather.Code >= 80);

            // снег — до раннего выхода: спрятали чёлку — он должен остановиться
            // UpdateSnow собирает строки причины и опрашивает систему — это не каждый кадр: раз в 250 мс,
            // а при смене «снег за окном» — сразу
            var wc = AppHost.Weather?.Code ?? 0;
            bool weatherSnow = wc is >= 71 and <= 77 or 85 or 86;
            long nowMs = Environment.TickCount64;
            if (weatherSnow != _lastWeatherSnow || nowMs - _snowCheckAt >= 250) { _snowCheckAt = nowMs; UpdateSnow(weatherSnow); }
            AnimMark("снег");
            if (Scaler.Visibility != Visibility.Visible || _oledHidden) return;
            UpdateMiniLive(); AnimMark("мини-плеер");
            AnimateDownloadRing(_frameDt);
            if (LoadRow.Rec && LoadRow.Visibility == Visibility.Visible) LoadRow.BlinkRec(); // OBS пишет — точка мигает и рядом с нагрузкой
            if (RecChip.Visibility == Visibility.Visible)
            {
                RecDot.Opacity = (DateTime.Now.Millisecond / 500) % 2 == 0 ? 1 : 0.25;
                if (RegionRecorder.Current is { } rr)
                {
                    var t = rr.Elapsed;
                    var txt = rr.Saving ? "СОХРАНЯЮ" : (t.TotalHours >= 1 ? t.ToString(@"h\:mm\:ss") : t.ToString(@"m\:ss"));
                    if (RecText.Text != txt) RecText.Text = txt;
                    // на паузе таймер мигает — видно, что запись стоит
                    RecText.Opacity = rr.Paused ? ((DateTime.Now.Millisecond / 500) % 2 == 0 ? 1 : 0.35) : 1;
                }
            }
            if (Buddy.Visibility == Visibility.Visible)
            {
                var m = AppHost.Media?.Current;
                bool playing = m != null && m.HasSession && m.IsPlaying;
                // такт: всплеск на каждый удар баса (не зависит от громкости), иначе — пик громкости
                float beat = 0;
                double bpm = 0, energy = 0;
                if (playing && AppHost.Spectrum.Running)
                {
                    bpm = AppHost.Spectrum.Bpm; energy = AppHost.Spectrum.Energy;
                    beat = (float)Math.Max(Math.Exp(-AppHost.Spectrum.SinceBeat * 7) * 0.5, energy * 0.6);
                }
                else if (playing) beat = AppHost.Audio?.Peak ?? 0;
                bool snowing = AppHost.Weather != null && (AppHost.Weather.Code >= 71 && AppHost.Weather.Code <= 77 || AppHost.Weather.Code == 85 || AppHost.Weather.Code == 86);
                UpdateWorking(idle);
                // ночью (23:00–6:00) Клоди хочет спать: засыпает уже через минуту без тебя, а пока ты здесь — зевает
                int hour = DateTime.Now.Hour;
                bool night = hour >= 23 || hour < 6;
                var mood = _aiBusy ? Helpers.Mood.Thinking
                    : State == IslandState.Toast && _currentToast?.Kind == ToastKind.Notification ? Helpers.Mood.Attention
                    : playing ? Helpers.Mood.Music
                    : idle > TimeSpan.FromMinutes(night ? 1 : 5) ? Helpers.Mood.Sleep
                    : DateTime.Now < _workingUntil ? Helpers.Mood.Working
                    : night ? Helpers.Mood.Drowsy
                    : Helpers.Mood.Idle;
                var outfit = OutfitForWeather();
                foreach (var b in _characters) { b.Beat = beat; b.Bpm = bpm; b.Energy = energy; b.Mood = mood; b.Outfit = outfit; b.Night = night; b.Snowing = snowing; }
            }
            if (MediaRow.Visibility == Visibility.Visible && CollapsedView.Visibility == Visibility.Visible)
            {
                var bars = _bars ??= InitBars();
                var spec = ReadSpectrum();
                float peak = spec == null ? (AppHost.Audio?.Peak ?? 0) : 0;
                double rise = Helpers.FrameClock.Lerp(0.75), fall = Helpers.FrameClock.Lerp(0.28);
                for (int i = 0; i < bars.Length; i++)
                {
                    double level;
                    if (spec != null)
                    {
                        // 6 полосок = 6 частей спектра: басы слева → высокие справа (среднее по своей части)
                        int from = i * spec.Length / bars.Length, to = (i + 1) * spec.Length / bars.Length;
                        double sum = 0;
                        for (int b = from; b < to; b++) sum += spec[b];
                        level = sum / Math.Max(1, to - from);
                    }
                    else level = peak * (0.55 + _rnd.NextDouble() * 0.6);
                    double target = 3 + Math.Min(15, level * 15);
                    // вверх быстро, вниз плавно — как у настоящего эквалайзера.
                    // Меняем масштаб, а не высоту: без пересчёта раскладки 30 раз в секунду
                    // Высоту копим в своём массиве: на мониторе 144–240 Гц шаг за кадр меньше 0,05 px,
                    // и раньше, сравнивая с уже нарисованным, полоски почти не двигались
                    var st = _barScale[i];
                    double cur = _barCur[i];
                    double k = target > cur ? rise : fall;
                    double next = cur + (target - cur) * k;
                    _barCur[i] = next;
                    if (Math.Abs(next - st.ScaleY * BarMax) > 0.05) st.ScaleY = next / BarMax;
                }
            }
            else if (IdleRow.Visibility == Visibility.Visible && DateTime.Now >= _nextBlink)
            {
                _nextBlink = DateTime.Now.AddSeconds(3 + _rnd.NextDouble() * 5);
                foreach (var eye in new[] { EyeL, EyeR })
                {
                    var a = new DoubleAnimation(14, 2, TimeSpan.FromMilliseconds(90)) { AutoReverse = true };
                    eye.BeginAnimation(HeightProperty, a);
                }
            }
        }

        /// <summary>Последняя ошибка загрузки погоды (null — всё хорошо) — вкладка «Погода» показывает её вместо вечного «Загружаю…».</summary>
        public string WeatherError { get; private set; }

        /// <summary>Автоповтор/сетевое событие: только если погода сейчас в ошибке и загрузка не идёт (не дублируем запросы).</summary>
        private async Task AutoRefreshWeather()
        {
            if (WeatherError == null || _weatherGate.CurrentCount == 0) return;
            await RefreshWeather();
        }

        /// <summary>Вернулась сеть или ПК проснулся — если погода в ошибке, повторяем через несколько секунд (событий обычно пачка).</summary>
        private void KickWeatherAfterNetwork()
        {
            Dispatcher.BeginInvoke(new Action(() =>
            {
                if (WeatherError == null) return;
                _weatherNetDebounce.Stop();
                _weatherNetDebounce.Start();
            }));
        }

        private void StartWeatherNetworkWatch()
        {
            _weatherAddrHandler = (_, __) => KickWeatherAfterNetwork();
            _weatherAvailHandler = (_, e) => { if (e.IsAvailable) KickWeatherAfterNetwork(); };
            _weatherPowerHandler = (_, e) => { if (e.Mode == Microsoft.Win32.PowerModes.Resume) KickWeatherAfterNetwork(); };
            System.Net.NetworkInformation.NetworkChange.NetworkAddressChanged += _weatherAddrHandler;
            System.Net.NetworkInformation.NetworkChange.NetworkAvailabilityChanged += _weatherAvailHandler;
            Microsoft.Win32.SystemEvents.PowerModeChanged += _weatherPowerHandler;
        }

        private void StopWeatherNetworkWatch()
        {
            if (_weatherAddrHandler != null) System.Net.NetworkInformation.NetworkChange.NetworkAddressChanged -= _weatherAddrHandler;
            if (_weatherAvailHandler != null) System.Net.NetworkInformation.NetworkChange.NetworkAvailabilityChanged -= _weatherAvailHandler;
            if (_weatherPowerHandler != null) Microsoft.Win32.SystemEvents.PowerModeChanged -= _weatherPowerHandler;
            _weatherAddrHandler = null; _weatherAvailHandler = null; _weatherPowerHandler = null;
            _weatherRetry.Stop(); _weatherNetDebounce.Stop();
        }

        public async Task RefreshWeather()
        {
            await _weatherGate.WaitAsync(); // одна загрузка за раз; продолжение — в потоке интерфейса
            try
            {
                await RefreshWeatherCore();
            }
            finally { _weatherGate.Release(); }
        }

        private async Task RefreshWeatherCore()
        {
            try
            {
                var s = AppSettings.Current;
                var weather = await WeatherService.LoadAsync(s.Latitude, s.Longitude, s.City);
                WeatherError = null;
                _weatherFailures = 0;
                _weatherRetry.Stop(); // успех — возвращаемся к обычному интервалу
                AppHost.SetWeather(weather);
                // Предупреждаем заранее: о грозе, граде и гололёде — за 2 часа, об остальном (дождь, снег, туман, ветер, мороз, жара) — за час.
                if (weather.NextAlert is { } alert && alert.At > weather.ForecastNow)
                {
                    bool severe = alert.Kind is "thunder" or "hail" or "sleet";
                    string key = alert.Kind + "|" + alert.At.ToString("yyyyMMddHH");
                    if (alert.At <= weather.ForecastNow.AddHours(severe ? 2 : 1) && key != _lastWeatherAlert)
                    {
                        _lastWeatherAlert = key;
                        ToastBus.Show(new Toast
                        {
                            Title = alert.Title + " около " + alert.At.ToString("HH:mm"),
                            Subtitle = weather.City, Icon = alert.Kind == "snow" ? Icons.Snow : Icons.Bell,
                            WeatherKind = Helpers.WeatherGlyph.KindForAlert(alert.Kind),
                            Important = severe, Duration = TimeSpan.FromSeconds(severe ? 7 : 5)
                        });
                    }
                }
            }
            catch (Exception ex)
            {
                WeatherError = Isle.Helpers.ErrorText.Short(ex); App.Log("weather: " + ex.GetType().Name);
                // Повтор с нарастающей паузой: 15 с, 30 с, 1, 2, потом каждые 5 минут
                _weatherFailures++;
                _weatherRetry.Stop();
                _weatherRetry.Interval = TimeSpan.FromSeconds(WeatherRetrySeconds[Math.Min(_weatherFailures, WeatherRetrySeconds.Length) - 1]);
                _weatherRetry.Start();
                AppHost.NotifyWeatherChanged();
            }
        }

        private void UpdateWeatherMini()
        {
            var w = AppHost.Weather;
            WeatherMini.Text = w == null ? "" : w.Glyph + " " + WeatherService.Deg(w.Temp) + "°";
            WeatherMini.ToolTip = w == null ? null : "Погода на улице · клик — раскрыть";
            if (State == IslandState.Collapsed) ShowCollapsedContent(true);
        }

        /// <summary>Скрывает остров от скриншотов, записи экрана и трансляций (если не включено обратное).</summary>
        public void ApplyCaptureVisibility()
        {
            if (_hwnd == IntPtr.Zero) return;
            Win32.SetWindowDisplayAffinity(_hwnd, AppSettings.Current.ShowInCaptures ? 0u : 0x11u);
        }

        /// <summary>Масштаб острова. Окно растёт вместе с ним — иначе края панели обрезаются.</summary>
        /// <summary>Высота свёрнутой чёлки сейчас (34, с загрузкой 54, с музыкой — по пилюле), без масштаба.</summary>
        private double _collapsedH = 34;

        public void ApplyScale()
        {
            Dispatcher.InvokeAsync(Helpers.NotchBar.Update, DispatcherPriority.Background); // полоса выреза — под новый размер чёлки
            double sc = Math.Clamp(AppSettings.Current.Scale, 0.7, 2.0);
            ScaleT.ScaleX = ScaleT.ScaleY = sc;
            // окно — «текущее состояние + запас» (см. MainWindow.Fit.cs); раскрытая панель — полный размер
            double fw = Math.Max(_sizeTarget.Width, double.IsNaN(Island.Width) ? 0 : Island.Width);
            double fh = Math.Max(_sizeTarget.Height, double.IsNaN(Island.Height) ? 0 : Island.Height);
            var need = State == IslandState.Expanded ? new Size(FullW * sc, FullH * sc) : FitNeed(fw, fh);
            SetWindowDip(need.Width, need.Height);
            PlaceWindow();
        }

        // ===================== Перетаскивание на полку =====================

        private void OnDrop(object sender, DragEventArgs e)
        {
            DropHint.Visibility = Visibility.Collapsed;
            if (e.Data.GetData(DataFormats.FileDrop) is string[] files && files.Length > 0)
            {
                AppHost.Shelf.Add(files);
                ToastBus.Show(new Toast
                {
                    Kind = ToastKind.Success, Title = "На полке: " + AppHost.Shelf.Items.Count,
                    Subtitle = files.Length == 1 ? System.IO.Path.GetFileName(files[0]) : "Добавлено файлов: " + files.Length,
                    Icon = Icons.Tray, Accent = Color.FromRgb(0xFF, 0xB5, 0x47)
                });
            }
        }
    }
}
