using System;
using System.Collections.Generic;
using System.Linq;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Threading;
using Isle.Services;
using Radios = Windows.Devices.Radios;

namespace Isle.Views
{
    public partial class ControlsView : UserControl, IIslandView
    {
        private static readonly TimeSpan ConfirmTime = TimeSpan.FromSeconds(3);
        private static readonly Brush On = new SolidColorBrush(Color.FromRgb(0xEC, 0xEC, 0xF1));
        private static readonly Brush Off = Brushes.Black;
        private static readonly Brush OnBorder = new SolidColorBrush(Color.FromRgb(0x4A, 0x4A, 0x52));
        private static readonly Brush DangerBg = new SolidColorBrush(Color.FromRgb(0x3A, 0x12, 0x14));
        private static readonly Brush DangerFg = new SolidColorBrush(Color.FromRgb(0xF8, 0x71, 0x71));

        private string _armed;
        private readonly DispatcherTimer _disarm = new() { Interval = ConfirmTime };
        private bool _fillingDevices, _settingVolume;

        // загрузка ЦП и памяти в плитке «Диспетчер» — обновляется, пока вкладка открыта
        private readonly DispatcherTimer _load = new() { Interval = TimeSpan.FromSeconds(2) };

        public ControlsView()
        {
            InitializeComponent();
            // клавиши: ↑/↓ — громкость на 5 %, M — звук вкл/выкл, пока не печатаем пароль и не стоим на ползунке
            Focusable = true; FocusVisualStyle = null;
            MouseLeftButtonDown += (_, __) => { if (!IsKeyboardFocusWithin) Focus(); };
            PreviewKeyDown += (_, e) =>
            {
                if (Keyboard.Modifiers != ModifierKeys.None || Keyboard.FocusedElement is TextBox or PasswordBox or Slider or Button) return;
                if (e.Key == Key.Up) { Volume.Value = Math.Clamp(Volume.Value + 5, 0, 100); e.Handled = true; }
                else if (e.Key == Key.Down) { Volume.Value = Math.Clamp(Volume.Value - 5, 0, 100); e.Handled = true; }
                else if (e.Key == Key.M) { OnMute(null, null); e.Handled = true; }
            };
            _load.Tick += (_, __) => ShowLoad();
            _barCpu = (ScaleTransform)CpuBar.RenderTransform; _barRam = (ScaleTransform)RamBar.RenderTransform;
            _barGpu = (ScaleTransform)GpuBar.RenderTransform; _barNet = (ScaleTransform)NetBar.RenderTransform;
            _sCpu = new Helpers.Smoother(v => _barCpu.ScaleX = v); _sRam = new Helpers.Smoother(v => _barRam.ScaleX = v);
            _sGpu = new Helpers.Smoother(v => _barGpu.ScaleX = v); _sNet = new Helpers.Smoother(v => _barNet.ScaleX = v);
            IsVisibleChanged += (_, __) =>
            {
                if (IsVisible) { SubscribeLoad(true); ShowLoad(); _load.Start(); if (_panel == "bt") _btTimer.Start(); }
                else { _load.Stop(); _btTimer.Stop(); SubscribeLoad(false); _loadShown = false; foreach (var sm in new[] { _sCpu, _sRam, _sGpu, _sNet }) sm.Enabled = false; } // вкладка скрыта — никакого опроса устройств и замеров нагрузки
            };
            Unloaded += (_, __) => SubscribeLoad(false);
            _btTimer.Tick += (_, __) => { if (_panel == "bt" && IsVisible) ScanBt(); else _btTimer.Stop(); };
            _disarm.Tick += (_, __) => Disarm();
            AppHost.Audio.VolumeChanged += (_, __) => SyncVolume();
            AppHost.Audio.DeviceChanged += () => { SyncVolume(); FillDevices(); };
        }

        public void OnShown()
        {
            WifiPanel.BeginAnimation(OpacityProperty, null);
            WifiPanel.Visibility = Visibility.Collapsed; // вкладка всегда открывается с плитками
            _panel = null;
            _btTimer.Stop();
            Cascade();
            Refresh();
        }

        /// <summary>Обновить состояния плиток (после переключения — без повторной анимации появления).</summary>
        private async void Refresh()
        {
            int turn = ++_refreshTurn; // вкладку обновили ещё раз, пока шёл опрос, — старый ответ не перезаписывает новый
            SyncVolume();
            FillDevices();
            MicBtn.IsChecked = !AppHost.Audio.MicMuted; // подсвечено = микрофон работает, как у остальных кнопок
            MicBtn.ToolTip = AppHost.Audio.MicMuted ? "Микрофон выключен — нажми, чтобы включить" : "Микрофон включён — нажми, чтобы выключить";

            // тема — из реестра, мгновенно: не ждём опроса сети, иначе плитка переключалась с задержкой
            bool dark = SystemControls.IsDarkTheme;
            ThemeStatus.Text = dark ? "Включена" : "Выключена";
            SetTile(ThemeTile, ThemeDot, ThemeIcon, dark);
            SetBadge(ThemeBadgeText, dark ? "Вкл" : "Выкл");
            SetBadge(TaskBadgeText, "Задачи");

            // Network() синхронный (адаптеры, WinRT) — на вкладке «Управление» при каждом показе считаем в фоне
            var net = await Task.Run(SystemControls.Network);
            if (turn != _refreshTurn) return;
            NetName.Text = net.name;
            NetStatus.Text = net.status;
            SetTile(NetBtn, NetDot, null, net.up);
            SetBadge(NetBadgeText, net.up ? "Вкл" : "Нет сети");

            var bt = await SystemControls.GetRadio(Radios.RadioKind.Bluetooth);
            if (turn != _refreshTurn) return;
            // имя подключённого устройства с прошлого раза не стираем, пока не пришёл новый список, — иначе оно мигало при каждом открытии
            if (bt != true) BtStatus.ToolTip = null;
            if (bt != true || BtStatus.ToolTip == null) BtStatus.Text = bt == null ? "Нет адаптера" : bt.Value ? "Включён" : "Выключен";
            SetTile(BtTile, BtDot, BtIcon, bt == true);
            SetBadge(BtBadgeText, bt == null ? "Нет" : bt.Value ? "Вкл" : "Выкл");
            if (bt == true)
            {
                // подключённые устройства: одно — по имени, несколько — числом (имена во всплывающей подсказке)
                var devices = await SystemControls.ConnectedBluetoothAsync();
                if (turn != _refreshTurn) return;
                if (devices.Count == 0) BtStatus.Text = "Включён";
                else if (devices.Count == 1) BtStatus.Text = devices[0];
                else BtStatus.Text = devices.Count + " " + Plural(devices.Count, "устройство", "устройства", "устройств");
                BtStatus.ToolTip = devices.Count > 0 ? string.Join("\n", devices) : null;
            }
            ShowLoad();
        }

        // ---------- нагрузка ПК: ЦП, память, видеокарта, сеть ----------

        private readonly ScaleTransform _barCpu, _barRam, _barGpu, _barNet;
        private readonly Helpers.Smoother _sCpu, _sRam, _sGpu, _sNet; // плавное движение полосок к новому значению
        private bool _loadShown;                                      // первое значение ставим сразу, без прокрутки с нуля
        private bool _loadOn;
        private bool _loadBaseline;                                   // ждём первый после подписки замер
        private int _refreshTurn;
        private double _netPeak = 1024 * 1024; // шкала полоски сети: недавний максимум, но не меньше 1 МБ/с

        private void SubscribeLoad(bool on)
        {
            if (_bench || on == _loadOn) return;
            _loadOn = on;
            if (on)
            {
                _loadBaseline = true;
                SystemLoad.Changed += OnLoad; SystemLoad.Start();
                ApplyLoad(SystemLoad.Latest);
                if (SystemLoad.Latest.Ram == 0) _loadShown = false; // замеров ещё не было — первый ставим сразу
            }
            else { SystemLoad.Changed -= OnLoad; SystemLoad.Stop(); }
        }

        private void OnLoad(LoadSnapshot s)
        {
            if (!IsVisible) return;
            // первый замер после запуска сервиса — только точка отсчёта: видеокарта в нём 0, процессор прежний. Показывали его
            // как есть — цифра видеокарты падала к нулю и через секунду ехала обратно
            bool baseline = _loadBaseline;
            _loadBaseline = false;
            if (baseline && s.HasGpu && _gpuShown > 0) s = s with { Gpu = _gpuShown };
            ApplyLoad(s);
            if (baseline) ShowLoad();
        }

        private int _gpuShown;

        private void ApplyLoad(LoadSnapshot s)
        {
            // вкладка скрыта (или стенд без окна) — ничего не анимируем, сразу встаём на значения
            bool anim = IsVisible && _loadShown;
            foreach (var sm in new[] { _sCpu, _sRam, _sGpu, _sNet }) sm.Enabled = anim;
            Roll(CpuVal, s.Cpu + " %", anim); _sCpu.To(s.Cpu / 100.0);
            Roll(RamVal, s.Ram + " %", anim); _sRam.To(s.Ram / 100.0);
            // нет счётчиков видеокарты (старая Windows, виртуалка) — ячейку прячем, остальные делят место
            int cols = s.HasGpu ? 4 : 3;
            if (GpuCell.Visibility == Visibility.Visible != s.HasGpu)
            {
                GpuCell.Visibility = s.HasGpu ? Visibility.Visible : Visibility.Collapsed;
                LoadGrid.Columns = cols;
            }
            _gpuShown = s.Gpu;
            if (s.HasGpu) { Roll(GpuVal, s.Gpu + " %", anim); _sGpu.To(s.Gpu / 100.0); }
            Roll(NetVal, "↓" + SystemLoad.FormatSpeed(s.NetDown), anim);
            double v = Math.Max(s.NetDown, s.NetUp);
            _netPeak = Math.Max(1024 * 1024, Math.Max(_netPeak * 0.97, v));
            _sNet.To(Math.Min(1, v / _netPeak));
            _loadShown = true;
        }

        private static void Roll(Helpers.RollingNumber n, string text, bool animate) { if (animate) n.SetText(text); else n.Snap(text); }

        /// <summary>Для стенда: выставить значения нагрузки (цифры прокручиваются, полоски едут), как при живом обновлении.</summary>
        public void SetLoad(int cpu, int ram, int gpu, double down, double up) => ApplyLoad(new LoadSnapshot(cpu, ram, gpu, down, up));

        /// <summary>Для стенда: вкладка «Управление» с вымышленной нагрузкой (gpu &lt; 0 — видеокарта недоступна).</summary>
        public static ControlsView BenchLoad(int cpu = 18, int ram = 61, int gpu = 7, double down = 3.0 * 1024 * 1024, double up = 0.4 * 1024 * 1024)
        {
            var v = BenchStill();
            v.ApplyLoad(new LoadSnapshot(cpu, ram, gpu, down, up));
            return v;
        }

        private void ShowLoad()
        {
            // пока вкладка открыта, берём замер фонового сервиса: он же двигает полоски, и два счётчика не спорят.
            // Отдельный замер давал «ЦП 0%» на первом показе (нет прошлой точки для разности)
            if (_loadOn)
            {
                var s = SystemLoad.Latest;
                LoadText.Text = "ЦП " + s.Cpu + "% · ОЗУ " + s.Ram + "%";
                return;
            }
            var (cpu, ram) = SystemControls.Load();
            LoadText.Text = "ЦП " + cpu + "% · ОЗУ " + ram + "%";
        }

        private static string Plural(int n, string one, string few, string many)
        {
            int m10 = n % 10, m100 = n % 100;
            return m10 == 1 && m100 != 11 ? one : m10 >= 2 && m10 <= 4 && (m100 < 12 || m100 > 14) ? few : many;
        }

        /// <summary>Включённое — белая плитка-иконка с чёрным глифом и светлой обводкой карточки, выключенное — чёрная с белым глифом.</summary>
        private static void SetTile(Button tile, Border dot, Helpers.Icon icon, bool on)
        {
            if (on) tile.BorderBrush = OnBorder; else tile.ClearValue(BorderBrushProperty);
            if (on) dot.Background = On; else dot.SetResourceReference(Border.BackgroundProperty, "Plate"); // выключенное — плашка темы (в «Закате» не чёрный квадрат)
            var ic = icon ?? (dot.Child as Helpers.Icon);
            if (ic != null) ic.Foreground = on ? Brushes.Black : new SolidColorBrush(Color.FromRgb(0xEC, 0xEC, 0xF1));
        }

        private static void SetBadge(TextBlock text, string value)
        {
            text.Text = value;
            ((Border)text.Parent).Visibility = string.IsNullOrEmpty(value) ? Visibility.Collapsed : Visibility.Visible;
        }

        /// <summary>Плитки, строка громкости и кнопки питания появляются каскадом: сдвиг 12 px снизу, шаг 70 мс.</summary>
        private void Cascade()
        {
            var items = new FrameworkElement[] { WifiTile, BtWrap, ThemeTile, TaskTile, VolumeCard, PowerRow };
            var ease = new QuinticEase { EasingMode = EasingMode.EaseOut };
            for (int i = 0; i < items.Length; i++)
            {
                var el = items[i];
                var begin = TimeSpan.FromMilliseconds(i * 70);
                var tt = el.RenderTransform as TranslateTransform;
                if (tt == null) el.RenderTransform = tt = new TranslateTransform();
                // до своей очереди элемент скрыт и сдвинут (базовые значения), анимация доводит до места и держит
                tt.Y = 12;
                el.Opacity = 0;
                tt.BeginAnimation(TranslateTransform.YProperty, new DoubleAnimation(12, 0, TimeSpan.FromMilliseconds(450)) { BeginTime = begin, EasingFunction = ease });
                el.BeginAnimation(OpacityProperty, new DoubleAnimation(0, 1, TimeSpan.FromMilliseconds(350)) { BeginTime = begin });
            }
        }

        private void OnNetwork(object s, RoutedEventArgs e) => SystemControls.OpenSettings("ms-settings:network");

        // ===== Сети Wi-Fi прямо в чёлке =====
        private bool _wifiScanning;
        private string _wifiOpenSsid; // у какой сети сейчас раскрыто поле пароля

        // какой список открыт поверх плиток: "wifi", "bt" или null
        private string _panel;
        private bool _bench;

        private void OnWifiList(object s, RoutedEventArgs e) => ShowPanel("wifi");
        private void OnBtList(object s, RoutedEventArgs e) => ShowPanel("bt");
        private void OnWifiBack(object s, RoutedEventArgs e) => ShowPanel(null);
        private void OnPanelRescan(object s, RoutedEventArgs e) { if (_panel == "bt") ScanBt(); else ScanWifi(); }
        private void OnBtSettings(object s, RoutedEventArgs e) => BluetoothDevices.OpenSettings();

        /// <summary>Список раскрывается из пилюли плитки (масштаб + прозрачность) и закрывается обратно кнопкой «‹».</summary>
        private void ShowPanel(string mode)
        {
            bool show = mode != null;
            _panel = mode;
            if (show)
            {
                WifiList.Children.Clear();
                _btShownOnce = false;
                PanelTitle.Text = mode == "bt" ? "Bluetooth" : "Wi-Fi";
                WifiHint.Text = mode == "bt" ? "ищу устройства…" : "ищу сети…"; // прошлый поиск мог ещё идти — новый не начнётся, и оставалась подсказка чужого списка
                BtSettingsLink.Visibility = mode == "bt" ? Visibility.Visible : Visibility.Collapsed;
                WifiPanel.RenderTransformOrigin = mode == "bt" ? new Point(0.4, 0.1) : new Point(0.15, 0.1);
            }
            _btTimer.Stop();
            var ease = new QuinticEase { EasingMode = EasingMode.EaseOut };
            var dur = TimeSpan.FromMilliseconds(show ? 150 : 120);
            if (show)
            {
                WifiPanel.Visibility = Visibility.Visible;
                if (_bench) return; // снимок стенда — сразу в конечном виде, без анимации и сканирования
                WifiPanel.BeginAnimation(OpacityProperty, new DoubleAnimation(0, 1, dur));
                WifiPanelScale.BeginAnimation(ScaleTransform.ScaleXProperty, new DoubleAnimation(0.92, 1, dur) { EasingFunction = ease });
                WifiPanelScale.BeginAnimation(ScaleTransform.ScaleYProperty, new DoubleAnimation(0.92, 1, dur) { EasingFunction = ease });
                if (mode == "bt") { ScanBt(); _btTimer.Start(); }
                else ScanWifi();
            }
            else
            {
                var fade = new DoubleAnimation(1, 0, dur);
                fade.Completed += (_, __) => { if (WifiPanel.Opacity < 0.05) WifiPanel.Visibility = Visibility.Collapsed; };
                WifiPanel.BeginAnimation(OpacityProperty, fade);
                WifiPanelScale.BeginAnimation(ScaleTransform.ScaleXProperty, new DoubleAnimation(1, 0.95, dur) { EasingFunction = ease });
                WifiPanelScale.BeginAnimation(ScaleTransform.ScaleYProperty, new DoubleAnimation(1, 0.95, dur) { EasingFunction = ease });
                _wifiOpenSsid = null;
                Refresh();
            }
        }

        private async void ScanWifi()
        {
            if (_wifiScanning) return;
            _wifiScanning = true;
            WifiHint.Text = "ищу сети…";
            var rot = (RotateTransform)WifiRescanIcon.RenderTransform;
            rot.BeginAnimation(RotateTransform.AngleProperty, new DoubleAnimation(0, 360, TimeSpan.FromMilliseconds(800)) { RepeatBehavior = RepeatBehavior.Forever });
            try
            {
                var (nets, error) = await SystemControls.WifiNetworksAsync();
                if (_panel != "wifi") return; // пока искали, открыли другой список или закрыли
                // Network() опрашивает адаптеры и WinRT-профиль подключения синхронно — считаем не на UI-потоке
                var current = await Task.Run(SystemControls.Network);
                if (_panel != "wifi") return;
                ShowWifiNets(nets, current.status, error);
            }
            finally
            {
                _wifiScanning = false;
                // значок обновления общий со списком Bluetooth: если там уже идёт поиск, его вращение не гасим
                if (!_btScanning) rot.BeginAnimation(RotateTransform.AngleProperty, null);
            }
        }

        private void ShowWifiNets(List<SystemControls.WifiNet> nets, string current, string error)
        {
            {
                // подключённая — первой
                // согласованное сравнение: прежнее (x, x) → −1 при 17+ сетях роняло Sort, и список застревал на «ищу сети…»
                nets = nets.OrderByDescending(n => n.Ssid == current).ThenByDescending(n => n.Signal).ToList();
                WifiList.Children.Clear();
                WifiHint.Text = error == null ? (nets.Count == 0 ? "сетей рядом не видно" : nets.Count + " " + Plural(nets.Count, "сеть", "сети", "сетей")) : "";
                if (error != null)
                    WifiList.Children.Add(new TextBlock { Text = error, TextWrapping = TextWrapping.Wrap, FontSize = 13, Foreground = (Brush)FindResource("Muted"), Margin = new Thickness(4, 6, 4, 0) });
                int i = 0;
                foreach (var n in nets)
                    AddRow(WifiRow(n, n.Ssid == current), i++, true);
            }
        }

        /// <summary>Строка списка; при первом показе въезжает каскадом, как плитки (при обновлении — без анимации).</summary>
        private void AddRow(FrameworkElement row, int i, bool animate)
        {
            WifiList.Children.Add(row);
            if (!animate || _bench) return;
            var tt = new TranslateTransform(0, 8);
            row.RenderTransform = tt;
            row.Opacity = 0;
            var begin = TimeSpan.FromMilliseconds(Math.Min(i, 10) * 35);
            tt.BeginAnimation(TranslateTransform.YProperty, new DoubleAnimation(8, 0, TimeSpan.FromMilliseconds(320)) { BeginTime = begin, EasingFunction = new QuinticEase { EasingMode = EasingMode.EaseOut } });
            row.BeginAnimation(OpacityProperty, new DoubleAnimation(0, 1, TimeSpan.FromMilliseconds(260)) { BeginTime = begin });
        }

        /// <summary>
        /// Строка сети: значок с силой сигнала, имя, «Подключено»/«Защищённая»/«Открытая» и кнопка «Подключить».
        /// Для новой защищённой сети по кнопке под строкой раскрывается поле пароля и «Войти».
        /// </summary>
        private FrameworkElement WifiRow(SystemControls.WifiNet n, bool connected)
        {
            var fg = (Brush)FindResource("Fg");
            var muted = (Brush)FindResource("Muted");
            var root = new StackPanel { Margin = new Thickness(0, 0, 0, 6) };
            var card = new Border { CornerRadius = new CornerRadius(14), Padding = new Thickness(10, 8, 8, 8) };
            card.SetResourceReference(Border.BackgroundProperty, "Plate");
            root.Children.Add(card);
            var g = new Grid();
            g.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            g.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
            g.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            card.Child = g;

            var dot = new Border { Width = 34, Height = 34, CornerRadius = new CornerRadius(11), Background = connected ? On : Brushes.Transparent, Margin = new Thickness(0, 0, 10, 0) };
            if (!connected) dot.SetResourceReference(Border.BackgroundProperty, "Plate");
            dot.Child = SignalGlyph(n.Signal, connected ? Brushes.Black : fg);
            g.Children.Add(dot);

            var text = new StackPanel { VerticalAlignment = VerticalAlignment.Center };
            Grid.SetColumn(text, 1);
            var title = new StackPanel { Orientation = Orientation.Horizontal };
            title.Children.Add(new TextBlock { Text = n.Ssid, FontSize = 14, FontWeight = FontWeights.SemiBold, Foreground = fg, TextTrimming = TextTrimming.CharacterEllipsis, MaxWidth = 260 });
            if (n.Secured) title.Children.Add(new Helpers.Icon { Data = Icons.Lock, Width = 12, Height = 12, Foreground = muted, Margin = new Thickness(6, 1, 0, 0), VerticalAlignment = VerticalAlignment.Center });
            text.Children.Add(title);
            var sub = new TextBlock { FontSize = 12, Foreground = muted, Margin = new Thickness(0, 1, 0, 0), TextTrimming = TextTrimming.CharacterEllipsis,
                Text = connected ? "Подключено" : (n.Secured ? "Защищённая" : "Открытая") + " · " + (n.Signal >= 70 ? "сильный сигнал" : n.Signal >= 40 ? "средний сигнал" : "слабый сигнал") };
            text.Children.Add(sub);
            g.Children.Add(text);

            if (connected) return root;

            var connect = PillButton("Подключить", false);
            Grid.SetColumn(connect, 2);
            g.Children.Add(connect);

            // поле пароля (раскрывается под строкой)
            var pwdRow = new Grid { Margin = new Thickness(44, 6, 0, 0), Visibility = Visibility.Collapsed };
            pwdRow.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
            pwdRow.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            var pwd = new PasswordBox { Height = 34, FontSize = 13, VerticalContentAlignment = VerticalAlignment.Center, ToolTip = "Пароль сети" };
            pwdRow.Children.Add(pwd);
            var login = PillButton("Войти", true);
            login.Margin = new Thickness(8, 0, 0, 0);
            Grid.SetColumn(login, 1);
            pwdRow.Children.Add(login);
            var status = new TextBlock { FontSize = 12, Margin = new Thickness(46, 4, 0, 0), Visibility = Visibility.Collapsed, TextWrapping = TextWrapping.Wrap };
            root.Children.Add(pwdRow);
            root.Children.Add(status);

            void Status(string msg, bool error)
            {
                status.Text = msg ?? "";
                status.Foreground = error ? DangerFg : muted;
                status.Visibility = string.IsNullOrEmpty(msg) ? Visibility.Collapsed : Visibility.Visible;
            }
            void OpenPassword()
            {
                _wifiOpenSsid = n.Ssid;
                // у остальных строк поле пароля сворачиваем — открыто только одно
                foreach (var other in WifiList.Children.OfType<StackPanel>())
                    if (other != root && other.Children.Count > 1) other.Children[1].Visibility = Visibility.Collapsed;
                pwdRow.Visibility = Visibility.Visible;
                pwdRow.BeginAnimation(OpacityProperty, new DoubleAnimation(0, 1, TimeSpan.FromMilliseconds(220)));
                Dispatcher.BeginInvoke(new Action(() => { pwd.Focus(); Keyboard.Focus(pwd); }), DispatcherPriority.Input);
            }
            async void Login()
            {
                if (pwd.Password.Length < 8) { Status("Пароль Wi-Fi — от 8 символов", true); Shake(pwdRow); return; }
                login.IsEnabled = pwd.IsEnabled = connect.IsEnabled = false;
                Status("Подключаюсь…", false);
                var err = await SystemControls.ConnectWifiWithPasswordAsync(n, pwd.Password);
                login.IsEnabled = pwd.IsEnabled = connect.IsEnabled = true;
                if (err == null) { pwd.Clear(); Connected(n); return; }
                Status(err, true);
                Shake(pwdRow);
                pwd.SelectAll(); pwd.Focus();
            }

            connect.Click += async (_, __) =>
            {
                if (!n.PasswordSupported) { SystemControls.OpenSettings("ms-settings:network-wifi"); Status("Корпоративная сеть — вход через Параметры Windows", false); return; }
                connect.IsEnabled = false;
                Status("Подключаюсь…", false);
                // знакомая Windows сеть подключается без пароля
                bool ok = await SystemControls.ConnectWifiAsync(n.Ssid);
                if (!ok && !n.Secured) ok = await SystemControls.ConnectWifiWithPasswordAsync(n, null) == null;
                connect.IsEnabled = true;
                if (ok) { Connected(n); return; }
                if (n.Secured) { Status(null, false); OpenPassword(); }
                else Status("Не удалось подключиться", true);
            };
            login.Click += (_, __) => Login();
            pwd.KeyDown += (_, e) => { if (e.Key == Key.Enter) { Login(); e.Handled = true; } else if (e.Key == Key.Escape) { pwdRow.Visibility = Visibility.Collapsed; e.Handled = true; } };
            if (_wifiOpenSsid == n.Ssid) OpenPassword();
            return root;
        }

        private void Connected(SystemControls.WifiNet n)
        {
            _wifiOpenSsid = null;
            ToastBus.Show(new Toast
            {
                Kind = ToastKind.Success, Title = n.Ssid,
                Subtitle = "Подключено · " + (n.Signal >= 70 ? "сильный сигнал" : n.Signal >= 40 ? "средний сигнал" : "слабый сигнал"),
                Icon = Icons.Wifi, ReplaceKey = "wifi", Important = true, Duration = TimeSpan.FromSeconds(3)
            });
            Refresh();
            ScanWifi();
        }

        /// <summary>Кнопка-пилюля: светлая (главное действие) или тёмная.</summary>
        private Button PillButton(string text, bool primary)
        {
            var b = new Button { Style = (Style)FindResource("Bare"), VerticalAlignment = VerticalAlignment.Center };
            b.Content = new Border
            {
                Height = 30, CornerRadius = new CornerRadius(15), Padding = new Thickness(13, 0, 13, 0),
                Background = primary ? On : (Brush)Application.Current.FindResource("ChipHover"),
                Child = new TextBlock { Text = text, FontSize = 12.5, FontWeight = FontWeights.SemiBold, VerticalAlignment = VerticalAlignment.Center,
                    Foreground = primary ? Brushes.Black : (Brush)FindResource("Fg") }
            };
            return b;
        }

        /// <summary>Значок Wi-Fi: дуги, которых не хватает до силы сигнала, — тусклые.</summary>
        private static FrameworkElement SignalGlyph(int signal, Brush fg)
        {
            int bars = signal >= 70 ? 3 : signal >= 40 ? 2 : signal > 0 ? 1 : 0;
            var grid = new Grid { Width = 18, Height = 18 };
            string[] arcs = { "M9.5 16a3 3 0 0 1 5 0", "M6.5 12.8a7.5 7.5 0 0 1 11 0", "M3.5 9.5a12 12 0 0 1 17 0" };
            for (int i = 0; i < arcs.Length; i++)
                grid.Children.Add(new Helpers.Icon { Data = arcs[i], Width = 18, Height = 18, Foreground = fg, StrokeWidth = 2, Opacity = i < bars ? 1 : 0.28 });
            grid.Children.Add(new Helpers.Icon { Data = "M12 19.5h.01", Width = 18, Height = 18, Foreground = fg, StrokeWidth = 2.6 });
            return grid;
        }

        private static void Shake(UIElement el)
        {
            var tt = new TranslateTransform();
            el.RenderTransform = tt;
            var a = new DoubleAnimationUsingKeyFrames { Duration = TimeSpan.FromMilliseconds(360) };
            foreach (var (t, x) in new[] { (0, 0.0), (60, -7.0), (120, 6.0), (180, -4.0), (240, 3.0), (300, -1.0), (360, 0.0) })
                a.KeyFrames.Add(new EasingDoubleKeyFrame(x, KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(t))));
            tt.BeginAnimation(TranslateTransform.XProperty, a);
        }

        // ===== Устройства Bluetooth прямо в чёлке =====
        // пока список открыт и вкладка видна — тихо обновляем раз в 8 с (подключилось / отключилось); иначе таймер стоит
        private readonly DispatcherTimer _btTimer = new() { Interval = TimeSpan.FromSeconds(8) };
        private bool _btScanning, _btShownOnce;

        private const string HeadphonesIcon = Icons.Headphones;
        private const string MouseIcon = Icons.Mouse;
        private const string GamepadIcon = Icons.Gamepad;

        private async void ScanBt()
        {
            if (_btScanning) return;
            _btScanning = true;
            bool first = !_btShownOnce;
            if (first) WifiHint.Text = "ищу устройства…";
            var rot = (RotateTransform)WifiRescanIcon.RenderTransform;
            rot.BeginAnimation(RotateTransform.AngleProperty, new DoubleAnimation(0, 360, TimeSpan.FromMilliseconds(800)) { RepeatBehavior = RepeatBehavior.Forever });
            try
            {
                var radio = await SystemControls.GetRadio(Radios.RadioKind.Bluetooth);
                var list = radio == true ? await BluetoothDevices.PairedAsync() : new List<BtDevice>();
                if (radio == true)
                {
                    var ghub = await DeviceBattery.GHubDevicesAsync();
                    foreach (var d in ghub)
                    {
                        var existing = list.FirstOrDefault(b => string.Equals(b.Name, d.Name, StringComparison.OrdinalIgnoreCase));
                        if (existing == null) list.Add(d);
                        else
                        {
                            if (existing.Battery == null) existing.Battery = d.Battery;
                            existing.Charging = d.Charging;
                            existing.Source = d.Source;
                        }
                    }
                    list = list.OrderByDescending(d => d.Connected).ThenBy(d => d.Name, StringComparer.CurrentCultureIgnoreCase).ToList();
                }
                if (_panel != "bt") return;
                ShowBtDevices(list, radio, first);
                _btShownOnce = true;
            }
            catch (Exception ex)
            {
                // async void — исключение не должно уйти в диспетчер; подсказка «ищу устройства…» не должна зависнуть
                Journal.Debug("bluetooth", "список: " + ex.GetType().Name);
                if (_panel == "bt") WifiHint.Text = "не получилось проверить";
            }
            finally
            {
                _btScanning = false;
                // значок обновления общий со списком Wi-Fi: если там уже идёт поиск, его вращение не гасим
                if (!_wifiScanning) rot.BeginAnimation(RotateTransform.AngleProperty, null);
            }
        }

        /// <summary>Сопряжённые устройства: подключённые сверху, у каждого — значок типа, состояние и заряд (если известен).</summary>
        private void ShowBtDevices(List<BtDevice> list, bool? radio, bool animate)
        {
            var muted = (Brush)FindResource("Muted");
            WifiList.Children.Clear();
            if (radio != true)
            {
                WifiHint.Text = radio == null ? "нет адаптера" : "выключен";
                var box = new StackPanel { Margin = new Thickness(4, 8, 4, 0) };
                box.Children.Add(new TextBlock { Text = radio == null ? "Bluetooth-адаптер не найден" : "Bluetooth выключен — включи, чтобы увидеть устройства",
                    TextWrapping = TextWrapping.Wrap, FontSize = 13, Foreground = muted });
                if (radio == false)
                {
                    var on = PillButton("Включить Bluetooth", true);
                    on.HorizontalAlignment = HorizontalAlignment.Left;
                    on.Margin = new Thickness(0, 10, 0, 0);
                    on.Click += async (_, __) =>
                    {
                        on.IsEnabled = false;
                        var r = await SystemControls.ToggleRadio(Radios.RadioKind.Bluetooth);
                        if (r == null) BluetoothDevices.OpenSettings();
                        _btShownOnce = false;
                        ScanBt();
                    };
                    box.Children.Add(on);
                }
                WifiList.Children.Add(box);
                return;
            }
            int connected = list.Count(d => d.Connected);
            WifiHint.Text = list.Count == 0 ? "нет сопряжённых устройств"
                : connected > 0 ? connected + " из " + list.Count + " подключено" : list.Count + " " + Plural(list.Count, "устройство", "устройства", "устройств");
            if (list.Count == 0)
                WifiList.Children.Add(new TextBlock { Text = "Сопряги устройство в Параметрах Windows — оно появится здесь", TextWrapping = TextWrapping.Wrap,
                    FontSize = 13, Foreground = muted, Margin = new Thickness(4, 6, 4, 0) });
            int i = 0;
            foreach (var d in list) AddRow(BtRow(d), i++, animate);
        }

        /// <summary>Строка устройства: значок типа (белый — подключено), имя, «Подключено»/«Не подключено», заряд.</summary>
        private FrameworkElement BtRow(BtDevice d)
        {
            var fg = (Brush)FindResource("Fg");
            var muted = (Brush)FindResource("Muted");
            // сами подключить/отключить наушники или мышь программы не могут (у Windows нет такого открытого API) —
            // строка ведёт в Параметры → Bluetooth, где это одна кнопка
            // строка — сама карточка во всю ширину, как у Wi-Fi (кнопка «Bare» центрировала содержимое,
            // и строки разной длины стояли посередине)
            var card = new Border { CornerRadius = new CornerRadius(14), Padding = new Thickness(10, 8, 12, 8), Margin = new Thickness(0, 0, 0, 6), Cursor = Cursors.Hand,
                ToolTip = d.Connected ? "Отключить — в Параметрах Bluetooth" : "Подключить — в Параметрах Bluetooth" };
            card.SetResourceReference(Border.BackgroundProperty, "Plate");
            card.MouseEnter += (_, __) => card.SetResourceReference(Border.BackgroundProperty, "ChipHover");
            card.MouseLeave += (_, __) => card.SetResourceReference(Border.BackgroundProperty, "Plate");
            card.MouseLeftButtonUp += (_, e) => { e.Handled = true; BluetoothDevices.OpenSettings(); };

            var g = new Grid();
            g.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            g.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
            g.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            card.Child = g;

            var dot = new Border { Width = 34, Height = 34, CornerRadius = new CornerRadius(11), Margin = new Thickness(0, 0, 10, 0) };
            if (d.Connected) dot.Background = On; else dot.SetResourceReference(Border.BackgroundProperty, "ChipBg");
            dot.Child = new Helpers.Icon { Data = KindIcon(d.Kind), Width = 17, Height = 17, Foreground = d.Connected ? Brushes.Black : fg };
            g.Children.Add(dot);

            var text = new StackPanel { VerticalAlignment = VerticalAlignment.Center };
            Grid.SetColumn(text, 1);
            text.Children.Add(new TextBlock { Text = d.Name, FontSize = 14, FontWeight = FontWeights.SemiBold, Foreground = fg, TextTrimming = TextTrimming.CharacterEllipsis });
            text.Children.Add(new TextBlock { Text = (d.Connected ? "Подключено" : "Не подключено") + KindLabel(d.Kind) + (string.IsNullOrEmpty(d.Source) ? "" : " · " + d.Source), FontSize = 12, Foreground = muted,
                Margin = new Thickness(0, 1, 0, 0), TextTrimming = TextTrimming.CharacterEllipsis });
            g.Children.Add(text);

            if (d.Battery is int b)
            {
                bool low = b <= 20;
                var bat = new StackPanel { Orientation = Orientation.Horizontal, VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(10, 0, 0, 0),
                    ToolTip = (d.Charging ? "Заряжается · " : "Заряд ") + b + " %" };
                if (d.Charging)
                    bat.Children.Add(new Helpers.Icon { Data = Icons.Bolt, Width = 13, Height = 13, Foreground = On, VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(0, 0, 3, 0) });
                bat.Children.Add(new Helpers.Icon { Data = Icons.Battery, Width = 16, Height = 16, Foreground = low ? DangerFg : muted, VerticalAlignment = VerticalAlignment.Center });
                var pct = new TextBlock { Text = b + "%", FontSize = 12.5, FontWeight = FontWeights.SemiBold, Foreground = low ? DangerFg : fg,
                    Margin = new Thickness(4, 0, 0, 0), VerticalAlignment = VerticalAlignment.Center };
                pct.Typography.NumeralAlignment = FontNumeralAlignment.Tabular;
                bat.Children.Add(pct);
                Grid.SetColumn(bat, 2);
                g.Children.Add(bat);
            }
            else if (d.Charging)
            {
                var charging = new StackPanel { Orientation = Orientation.Horizontal, VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(10, 0, 0, 0), ToolTip = "Устройство заряжается" };
                charging.Children.Add(new Helpers.Icon { Data = Icons.Bolt, Width = 13, Height = 13, Foreground = On, VerticalAlignment = VerticalAlignment.Center });
                charging.Children.Add(new TextBlock { Text = "Заряжается", FontSize = 11.5, Foreground = muted, Margin = new Thickness(4, 0, 0, 0), VerticalAlignment = VerticalAlignment.Center });
                Grid.SetColumn(charging, 2);
                g.Children.Add(charging);
            }
            return card;
        }

        private static string KindIcon(BtKind k) => k switch
        {
            BtKind.Audio => HeadphonesIcon,
            BtKind.Mouse => MouseIcon,
            BtKind.Keyboard => Icons.Keyboard,
            BtKind.Phone => Icons.Phone,
            BtKind.Computer => Icons.Monitor,
            BtKind.Gamepad => GamepadIcon,
            _ => Icons.Bluetooth
        };

        private static string KindLabel(BtKind k) => k switch
        {
            BtKind.Audio => " · звук",
            BtKind.Mouse => " · мышь",
            BtKind.Keyboard => " · клавиатура",
            BtKind.Phone => " · телефон",
            BtKind.Computer => " · компьютер",
            BtKind.Gamepad => " · геймпад",
            _ => ""
        };

        /// <summary>
        /// Для снимков стенда: вкладка «Управление» с вымышленными данными, без обращения к Wi-Fi/Bluetooth.
        /// showList: "bt" — открыт список Bluetooth, "wifi" — список сетей, null — только плитки.
        /// </summary>
        public static ControlsView BenchStill(string showList = null)
        {
            var v = new ControlsView { _bench = true };
            v.Width = 868; v.Height = 400; // место вкладки в развёрнутом острове (900×470 минус поля и строка вкладок)
            v.NetName.Text = "Wi-Fi"; v.NetStatus.Text = "Home-5G";
            SetTile(v.NetBtn, v.NetDot, null, true); SetBadge(v.NetBadgeText, "Вкл");
            v.BtStatus.Text = "WH-1000XM4";
            SetTile(v.BtTile, v.BtDot, v.BtIcon, true); SetBadge(v.BtBadgeText, "Вкл");
            v.ThemeStatus.Text = "Включена"; SetTile(v.ThemeTile, v.ThemeDot, v.ThemeIcon, true); SetBadge(v.ThemeBadgeText, "Вкл");
            SetBadge(v.TaskBadgeText, "Задачи"); v.LoadText.Text = "ЦП 12% · ОЗУ 48%";
            v.SyncVolume(); v.FillDevices();
            if (showList == "bt")
            {
                v.ShowPanel("bt");
                v.ShowBtDevices(new List<BtDevice>
                {
                    new() { Name = "WH-1000XM4", Kind = BtKind.Audio, Connected = true, Battery = 80 },
                    new() { Name = "MX Master 3S", Kind = BtKind.Mouse, Connected = true, Battery = 15 },
                    new() { Name = "Keychron K2", Kind = BtKind.Keyboard, Connected = false },
                    new() { Name = "Pixel 8", Kind = BtKind.Phone, Connected = false },
                    new() { Name = "Xbox Wireless Controller", Kind = BtKind.Gamepad, Connected = false },
                }, true, false);
            }
            else if (showList == "wifi")
            {
                v.ShowPanel("wifi");
                v.ShowWifiNets(new List<SystemControls.WifiNet>
                {
                    new() { Ssid = "Home-5G", Signal = 92, Secured = true, Auth = "WPA2-Personal" },
                    new() { Ssid = "Cafe Free", Signal = 55, Secured = false, Auth = "Open" },
                    new() { Ssid = "Neighbors", Signal = 30, Secured = true, Auth = "WPA3-Personal" },
                }, "Home-5G", null);
            }
            return v;
        }

        private async void OnBluetooth(object s, RoutedEventArgs e)
        {
            _refreshTurn++; // опрос, начатый до нажатия, уже не нужен
            BtStatus.ToolTip = null;
            BtStatus.Text = "…";
            var r = await SystemControls.ToggleRadio(Radios.RadioKind.Bluetooth);
            if (r == null) SystemControls.OpenSettings("ms-settings:bluetooth");
            Refresh();
        }

        private void OnTheme(object s, RoutedEventArgs e)
        {
            SystemControls.SetDarkTheme(!SystemControls.IsDarkTheme);
            Refresh();
        }

        private void OnTaskMgr(object s, RoutedEventArgs e) => SystemControls.TaskManager();

        // ---------- Звук ----------

        private void SyncVolume()
        {
            _settingVolume = true;
            // ползунок тянут — не двигаем его под рукой: устройства с грубым шагом громкости возвращают округлённое значение
            var v = Volume.IsMouseCaptureWithin ? Volume.Value : AppHost.Audio.Volume * 100;
            Volume.Value = v;
            VolText.Text = ((int)Math.Round(v)).ToString();
            VolIcon.Kind = AppHost.Audio.Muted || v < 0.5 ? "Mute" : "Volume";
            _settingVolume = false;
        }

        private void OnVolume(object s, RoutedPropertyChangedEventArgs<double> e)
        {
            if (VolText == null) return;
            VolText.Text = ((int)Math.Round(e.NewValue)).ToString();
            if (_settingVolume) return;
            AppHost.Audio.Volume = (float)(e.NewValue / 100.0);
            if (AppHost.Audio.Muted && e.NewValue > 0) AppHost.Audio.Muted = false; // как на «Главной»: подняли громкость — звук включается
            VolIcon.Kind = AppHost.Audio.Muted || e.NewValue < 0.5 ? "Mute" : "Volume"; // на нуле — перечёркнутый динамик
        }

        /// <summary>Колёсико над ползунком: шаг 2 % (как в системном микшере), вверх — громче. Прокрутку чёлки не трогаем.</summary>
        private void OnVolumeWheel(object s, MouseWheelEventArgs e)
        {
            Volume.Value = Math.Clamp(Volume.Value + (e.Delta > 0 ? 2 : -2), 0, 100);
            e.Handled = true;
        }

        private void OnMute(object s, RoutedEventArgs e)
        {
            AppHost.Audio.Muted = !AppHost.Audio.Muted;
            SyncVolume(); // на нулевой громкости значок остаётся перечёркнутым
        }

        private void OnMic(object s, RoutedEventArgs e)
        {
            bool mute = MicBtn.IsChecked != true;
            AppHost.Audio.MicMuted = mute;
            bool muted = AppHost.Audio.MicMuted;
            MicBtn.IsChecked = !muted; // микрофона нет или Windows не дала — кнопка показывает, как есть на самом деле
            if (muted != mute) { ToastBus.Show(new Toast { Title = "Не получилось переключить микрофон", Icon = Icons.Mic, ReplaceKey = "mic", Important = true }); return; }
            MicBtn.ToolTip = AppHost.Audio.MicMuted ? "Микрофон выключен — нажми, чтобы включить" : "Микрофон включён — нажми, чтобы выключить";
            ToastBus.Show(new Toast { Title = AppHost.Audio.MicMuted ? "Микрофон выключен" : "Микрофон включён", Icon = Icons.Mic, On = !AppHost.Audio.MicMuted, ReplaceKey = "mic", Important = true });
        }

        private void FillDevices()
        {
            _fillingDevices = true;
            var list = AppHost.Audio.OutputDevices();
            Devices.ItemsSource = list;
            Devices.SelectedItem = list.FirstOrDefault(d => d.Id == AppHost.Audio.DeviceId);
            _fillingDevices = false;
        }

        private void OnDevicesOpen(object s, EventArgs e) { AppHost.Window.SuppressAutoCollapse = true; FillDevices(); }
        private void OnDevicesClosed(object s, EventArgs e) => AppHost.Window.SuppressAutoCollapse = false;

        private void OnDevice(object s, SelectionChangedEventArgs e)
        {
            if (_fillingDevices || Devices.SelectedItem is not AudioDevice d) return;
            if (d.Id != AppHost.Audio.DeviceId) AppHost.Audio.SetDefault(d.Id);
        }

        // ---------- Питание: подтверждение вторым нажатием ----------

        private void OnPower(object sender, RoutedEventArgs e)
        {
            var key = (string)((Button)sender).Tag;
            if (_armed != key)
            {
                Arm(key);
                return;
            }
            Disarm();
            switch (key)
            {
                case "lock": AppHost.Window.Collapse(); SystemControls.Lock(); break;
                case "sleep": AppHost.Window.Collapse(); SystemControls.Sleep(); break;
                case "restart": SystemControls.Restart(); break;
                case "shutdown": SystemControls.Shutdown(); break;
            }
        }

        private (Button btn, TextBlock text, Border bar, string label) Parts(string key) => key switch
        {
            "lock" => (LockBtn, LockText, LockBar, "Блокировка"),
            "sleep" => (SleepBtn, SleepText, SleepBar, "Сон"),
            "restart" => (RestartBtn, RestartText, RestartBar, "Перезагрузка"),
            _ => (ShutdownBtn, ShutdownText, ShutdownBar, "Выключение")
        };

        private void Arm(string key)
        {
            Disarm();
            _armed = key;
            var (btn, text, bar, _) = Parts(key);
            btn.Background = DangerBg;
            // подсветка при наведении в шаблоне перекрывает фон кнопки — красим сам элемент шаблона
            if (btn.Template?.FindName("b", btn) is Border tb) tb.Background = DangerBg;
            btn.BorderBrush = DangerFg;
            btn.Foreground = DangerFg;
            text.Text = "Нажми ещё раз";
            bar.Visibility = Visibility.Visible;
            var scale = (ScaleTransform)bar.RenderTransform;
            scale.BeginAnimation(ScaleTransform.ScaleXProperty, new DoubleAnimation(1, 0, ConfirmTime));
            _disarm.Stop(); _disarm.Start();
        }

        private void Disarm()
        {
            _disarm.Stop();
            foreach (var k in new[] { "lock", "sleep", "restart", "shutdown" })
            {
                var (btn, text, bar, label) = Parts(k);
                btn.ClearValue(BackgroundProperty);
                if (btn.Template?.FindName("b", btn) is Border tb) tb.ClearValue(Border.BackgroundProperty);
                btn.ClearValue(BorderBrushProperty);
                btn.ClearValue(ForegroundProperty);
                text.Text = label;
                bar.Visibility = Visibility.Hidden;
                ((ScaleTransform)bar.RenderTransform).BeginAnimation(ScaleTransform.ScaleXProperty, null);
            }
            _armed = null;
        }
    }
}
