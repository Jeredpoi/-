using System;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Runtime.InteropServices;
using Isle.Native;
using Isle.Services;

namespace Isle.Helpers
{
    /// <summary>
    /// Прозрачный слой «сквозь мышь» во всю высоту экрана под островом: на нём летят комья снега, сорвавшиеся с окон
    /// (окно острова ниже своей высоты рисовать не может). Живёт, только пока есть хотя бы один ком.
    /// Рисуется тремя независимыми слоями: сугробы (меняются редко), снежинки с бульдозером (40–60 Гц) и комья с пылью (60 Гц) —
    /// каждый перерисовывается только когда в нём что-то сдвинулось, и записанные команды остальных слоёв не пересоздаются.
    /// </summary>
    internal sealed class FallingSnowOverlay : Window
    {
        private readonly TranslateTransform _shift = new();       // слой начинается не с верха экрана / координаты острова → экрана
        private readonly PileLayer _piles;
        private readonly FlakeLayer _flakes;
        private readonly ClumpLayer _clumps;

        /// <param name="full">Режим «на весь экран». Полоска под островом всегда идёт обычным прозрачным (layered) путём:
        /// она маленькая, а GPU-путь у WPF со временем может дать мутный серый фон (как было у самого острова).</param>
        public FallingSnowOverlay(bool full)
        {
            Full = full;
            _piles = new PileLayer(_shift);
            _flakes = new FlakeLayer(_shift);
            _clumps = new ClumpLayer(_shift);
            WindowStyle = WindowStyle.None;
            ResizeMode = ResizeMode.NoResize;
            string why = "полоска под островом";
            _gpu = full && GpuWindow.Probe(out why);
            AllowsTransparency = !_gpu;   // GPU-путь: без layered-окна, прозрачность даёт DWM
            Background = Brushes.Transparent;
            Journal.Debug("snow", _gpu ? "оверлей: GPU" : "оверлей: layered (фолбэк, " + why + ")");
            ShowInTaskbar = false;
            ShowActivated = false;
            Topmost = true;
            IsHitTestVisible = false;
            Focusable = false;
            var grid = _root = new Grid { IsHitTestVisible = false };
            grid.Children.Add(_piles);
            grid.Children.Add(_flakes);
            grid.Children.Add(_clumps);
            Content = grid;
            SourceInitialized += (_, __) =>
            {
                var hwnd = new WindowInteropHelper(this).Handle;
                HwndSource.FromHwnd(hwnd)?.AddHook(Hook);
                if (_gpu) Subclass(hwnd);
                EnsureStyle(hwnd);
            };
        }

        private readonly bool _gpu;
        /// <summary>Для какого режима создано окно (путь отрисовки выбирается при создании и потом не меняется).</summary>
        public bool Full { get; }
        private Grid _root;

        [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern IntPtr FindWindow(string cls, string title);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string cls, string title);
        [DllImport("user32.dll")] private static extern IntPtr GetWindow(IntPtr hwnd, uint cmd);
        [DllImport("user32.dll")] private static extern bool SetWindowPos(IntPtr hwnd, IntPtr after, int x, int y, int cx, int cy, uint flags);

        private long _zAt;

        /// <summary>Окно рабочего стола со значками (Progman или WorkerW, в котором лежит SHELLDLL_DefView).</summary>
        private static IntPtr DesktopHost()
        {
            var progman = FindWindow("Progman", null);
            if (progman != IntPtr.Zero && FindWindowEx(progman, IntPtr.Zero, "SHELLDLL_DefView", null) != IntPtr.Zero) return progman;
            for (IntPtr w = FindWindowEx(IntPtr.Zero, IntPtr.Zero, "WorkerW", null); w != IntPtr.Zero; w = FindWindowEx(IntPtr.Zero, w, "WorkerW", null))
                if (FindWindowEx(w, IntPtr.Zero, "SHELLDLL_DefView", null) != IntPtr.Zero) return w;
            return progman;
        }

        /// <summary>
        /// Снег «на весь экран» — как за стеклом: слой лежит сразу над рабочим столом и под всеми окнами программ.
        /// Окна его закрывают, а снег под ними продолжает идти — свернул окно, и он уже на середине экрана.
        /// Порядок окон проверяем не чаще двух раз в секунду и двигаем, только если слой «всплыл».
        /// </summary>
        private void KeepAboveDesktop(IntPtr hwnd, bool force)
        {
            long now = Environment.TickCount64;
            if (!force && now - _zAt < 500) return;
            _zAt = now;
            try
            {
                var desk = DesktopHost();
                if (desk == IntPtr.Zero || hwnd == IntPtr.Zero) return;
                const uint GwHwndPrev = 3;
                const uint Flags = 0x0001 | 0x0002 | 0x0010 | 0x0200; // NOSIZE | NOMOVE | NOACTIVATE | NOOWNERZORDER
                var above = GetWindow(desk, GwHwndPrev);
                if (above == hwnd) return;                           // уже прямо над рабочим столом
                // встаём под окно, которое сейчас прямо над рабочим столом; если над ним только «поверх всех» — просто в начало обычных окон
                bool aboveTopmost = above != IntPtr.Zero && (Win32.GetWindowLong(above, -20) & 0x8) != 0;
                SetWindowPos(hwnd, above == IntPtr.Zero || aboveTopmost ? new IntPtr(-2) /* HWND_NOTOPMOST */ : above, 0, 0, 0, 0, Flags);
            }
            catch { }
        }

        /// <summary>Слой снова показан (вернулись на рабочий стол) — снег мягко проявляется, а не возникает рывком.</summary>
        private void FadeIn()
        {
            var a = new System.Windows.Media.Animation.DoubleAnimation(0, 1, TimeSpan.FromMilliseconds(220))
            { EasingFunction = new System.Windows.Media.Animation.CubicEase { EasingMode = System.Windows.Media.Animation.EasingMode.EaseOut } };
            _root.BeginAnimation(OpacityProperty, a);
        }

        private const int WsExLayered = 0x80000, WsExTransparent = 0x20, WsExToolWindow = 0x80, WsExNoActivate = 0x08000000;

        /// <summary>
        /// Окно «сквозь мышь»: клики проходят насквозь, только если у окна есть ОБА бита — WS_EX_LAYERED и WS_EX_TRANSPARENT.
        /// WPF у окна без AllowsTransparency может сам снять layered — тогда клики перестают проходить. Если бит слетел,
        /// заново ставим стиль и всю GPU-настройку (layered + альфа 255 + DWM-рамка + прозрачный фон), иначе слой станет мутным.
        /// Проверка дешёвая: стиль пишется, только когда что-то слетело.
        /// </summary>
        private void EnsureStyle(IntPtr hwnd)
        {
            if (hwnd == IntPtr.Zero) return;
            // не чаще раза в секунду и не больше 5 починок за жизнь окна: если WPF упорно снимает стиль, не воюем с ним
            // (иначе они перебивают друг друга и поток интерфейса зависает)
            long now = Environment.TickCount64;
            if (_styled && now - _styleAt < 1000) return;
            _styleAt = now;
            const int GwlExStyle = -20;
            int need = WsExTransparent | WsExToolWindow | WsExNoActivate | (_gpu ? WsExLayered : 0);
            int ex = Win32.GetWindowLong(hwnd, GwlExStyle);
            if (_styled && ((ex & need) == need || _repairs >= 5)) return;
            if (_styled) { _repairs++; Journal.Debug("snow", "оверлей: стиль окна сброшен, чиню (" + _repairs + ")"); }
            Win32.SetWindowLong(hwnd, GwlExStyle, ex | need);
            if (_gpu) GpuWindow.Apply(hwnd, "snow");
            _styled = true;
        }
        private long _styleAt;
        private int _repairs;
        private bool _styled;

        /// <summary>Страховка на уровне сообщений: окно не принимает мышь и не активируется; если WPF поменял стиль — чиним после.</summary>
        private IntPtr Hook(IntPtr hwnd, int msg, IntPtr wParam, IntPtr lParam, ref bool handled)
        {
            const int WmNcHitTest = 0x0084, WmMouseActivate = 0x0021;
            switch (msg)
            {
                case WmNcHitTest: handled = true; return new IntPtr(-1);          // HTTRANSPARENT
                case WmMouseActivate: handled = true; return new IntPtr(3);       // MA_NOACTIVATE
            }
            return IntPtr.Zero;
        }

        private delegate IntPtr WndProcFn(IntPtr hwnd, int msg, IntPtr wParam, IntPtr lParam);
        [DllImport("user32.dll", EntryPoint = "SetWindowLongPtrW")] private static extern IntPtr SetWndProc(IntPtr hwnd, int index, WndProcFn proc);
        [DllImport("user32.dll", EntryPoint = "SetWindowLongPtrW")] private static extern IntPtr SetWndProcPtr(IntPtr hwnd, int index, IntPtr proc);
        [DllImport("user32.dll", EntryPoint = "CallWindowProcW")] private static extern IntPtr CallWindowProc(IntPtr prev, IntPtr hwnd, int msg, IntPtr wParam, IntPtr lParam);
        private WndProcFn _proc;      // держим ссылку, чтобы делегат не собрал сборщик мусора
        private IntPtr _prevProc;

        /// <summary>Своя оконная процедура поверх WPF: она видит WM_STYLECHANGING уже после обработчика WPF и последней правит стиль.</summary>
        private void Subclass(IntPtr hwnd)
        {
            if (_proc != null || hwnd == IntPtr.Zero) return;
            _proc = OuterProc;
            _prevProc = SetWndProc(hwnd, -4 /* GWLP_WNDPROC */, _proc);
            if (_prevProc == IntPtr.Zero) { _proc = null; Journal.Debug("snow", "оверлей: не удалось подменить оконную процедуру"); }
        }

        private IntPtr OuterProc(IntPtr hwnd, int msg, IntPtr wParam, IntPtr lParam)
        {
            const int WmStyleChanging = 0x007C, GwlExStyle = -20, WmNcDestroy = 0x0082;
            var prev = _prevProc;
            // окно уничтожается — возвращаем процедуру WPF, чтобы после закрытия окна никто не звал наш делегат
            if (msg == WmNcDestroy) { SetWndProcPtr(hwnd, -4, prev); _prevProc = IntPtr.Zero; }
            var r = CallWindowProc(prev, hwnd, msg, wParam, lParam);
            if (msg == WmStyleChanging && _styled && wParam.ToInt32() == GwlExStyle) KeepExStyle(lParam);
            return r;
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct StyleStruct { public int Old, New; }

        /// <summary>
        /// WPF у окна без AllowsTransparency сам снимает WS_EX_LAYERED. Без него слой на весь экран становится серым
        /// и перестаёт пропускать клики (WindowFromPoint видит его над рабочим столом). Не воюем повторной записью стиля
        /// (так зависал остров), а прямо в WM_STYLECHANGING возвращаем нужные биты в новый стиль — смены просто не происходит.
        /// </summary>
        private void KeepExStyle(IntPtr lParam)
        {
            var ss = Marshal.PtrToStructure<StyleStruct>(lParam);
            // WPF вычищает layered ещё до нас (в своём обработчике этого же сообщения), поэтому биты ставим всегда, а не «если были»
            int keep = WsExTransparent | WsExToolWindow | WsExNoActivate | (_gpu ? WsExLayered : 0);
            if ((ss.New & keep) == keep) return;
            ss.New |= keep;
            Marshal.StructureToPtr(ss, lParam, false);
            if (_keeps++ < 3) Journal.Debug("snow", "оверлей: попытка снять стиль окна отклонена");
        }
        private int _keeps;

        private void SetBounds(double left, double top, double width, double height)
        {
            // До первого показа Top, Width и Height могут быть NaN.
            if (Left != left) Left = left;
            if (Top != top) Top = top;
            if (Width != width) Width = width;
            if (Height != height) Height = height;
        }

        /// <summary>Встать поверх окна острова (те же координаты) до низа экрана и перерисовать нужные слои.</summary>
        public void Present(Window source, SnowClump[] clumps, int count, SnowPuff[] puffs, int puffCount,
                            Geometry floorCap, double floorTop, double screenBottom, bool redrawPiles, bool redrawClumps,
                            Action<DrawingContext> plowDraw = null, double plowY = double.NaN, bool redrawFlakes = false)
        {
            double w = source.ActualWidth > 0 ? source.ActualWidth : source.Width;
            double h = Math.Max(100, screenBottom);
            // окно-слой прозрачное (layered) — каждый кадр система копирует всю его площадь, поэтому
            // держим его не во весь экран, а только на полосе, где сейчас есть комья, пудра и намёт
            double lo = double.MaxValue, hi = double.MinValue;
            for (int i = 0; i < count && i < clumps.Length; i++) { lo = Math.Min(lo, clumps[i].Y); hi = Math.Max(hi, clumps[i].Y); }
            for (int i = 0; i < puffCount && i < puffs.Length; i++) { lo = Math.Min(lo, puffs[i].Y); hi = Math.Max(hi, puffs[i].Y); }
            if (floorCap != null && !double.IsNaN(floorTop)) { lo = Math.Min(lo, floorTop - 40); hi = Math.Max(hi, floorTop + 4); }
            // бульдозер (ручной вызов вне полноэкранного режима): полоса должна его захватывать
            if (plowDraw != null && !double.IsNaN(plowY)) { lo = Math.Min(lo, plowY - 80); hi = Math.Max(hi, plowY + 8); }
            if (lo > hi) { lo = 0; hi = 1; }
            // запас и шаг 96 точек — чтобы окно не меняло размер на каждом кадре
            double top = Math.Clamp(Math.Floor((lo - 40) / 96) * 96, 0, h - 1);
            double bottom = Math.Clamp(Math.Ceiling((hi + 40) / 96) * 96, top + 1, h);
            bool moved = Math.Abs(_shift.Y + top) > 0.5 || _shift.X != 0;
            _shift.X = 0;
            SetBounds(source.Left, source.Top + top, w, bottom - top);
            if (!Topmost) Topmost = true;   // комья из-под острова летят поверх всего
            _shift.Y = -top;
            _piles.Set(null, floorCap, double.IsNaN(floorTop) ? 0 : floorTop, 0);
            _flakes.Draw = plowDraw;
            _clumps.Set(clumps, count, puffs, puffCount);
            bool wasShown = IsVisible;
            if (!wasShown) { Show(); FadeIn(); }
            EnsureStyle(new WindowInteropHelper(this).Handle);
            Invalidate(redrawPiles || moved || !wasShown, redrawFlakes || moved || !wasShown, redrawClumps || moved || !wasShown);
        }

        /// <summary>
        /// Режим «снег на весь экран»: окно во весь основной экран; сугробы окон, снежинки с бульдозером и комья/пыль/намёт —
        /// три слоя, каждый перерисовывается по своему флагу. Пока ничего не двигается, слои не трогаем.
        /// </summary>
        public void PresentFull(Window host, SnowClump[] clumps, int count, SnowPuff[] puffs, int puffCount,
                                Geometry floorCap, double floorTop, double floorLeft,
                                Action<DrawingContext> drawPiles, Action<DrawingContext> drawFlakes,
                                bool redrawPiles, bool redrawFlakes, bool redrawClumps)
        {
            double w = SystemParameters.PrimaryScreenWidth, h = SystemParameters.PrimaryScreenHeight;
            SetBounds(0, 0, w, h);
            bool zForce = Topmost;
            if (Topmost) Topmost = false;   // на весь экран — под окнами программ, а не поверх них
            // координаты снега — от окна острова; слою нужен сдвиг на его положение на экране
            bool moved = false;
            if (Math.Abs(_shift.X - host.Left) > 0.5 || Math.Abs(_shift.Y - host.Top) > 0.5)
            {
                _shift.X = host.Left; _shift.Y = host.Top; moved = true;
            }
            _piles.Set(drawPiles, floorCap, double.IsNaN(floorTop) ? 0 : floorTop, floorLeft);
            _flakes.Draw = drawFlakes;
            _clumps.Set(clumps, count, puffs, puffCount);
            bool wasShown = IsVisible;
            if (!wasShown) { Show(); FadeIn(); }
            EnsureStyle(new WindowInteropHelper(this).Handle);
            KeepAboveDesktop(new WindowInteropHelper(this).Handle, zForce || !wasShown);
            bool all = moved || !wasShown;
            Invalidate(redrawPiles || all, redrawFlakes || all, redrawClumps || all);
        }

        private void Invalidate(bool piles, bool flakes, bool clumps)
        {
            if (piles) _piles.InvalidateVisual();
            if (flakes) _flakes.InvalidateVisual();
            if (clumps) _clumps.InvalidateVisual();
        }

        private static T Frozen<T>(T f) where T : Freezable { f.Freeze(); return f; }

        /// <summary>Сугробы на окнах (делегат из SnowFall) и намёт на панели задач.</summary>
        private sealed class PileLayer : FrameworkElement
        {
            private readonly TranslateTransform _shift;
            private Action<DrawingContext> _draw;
            private Geometry _floorCap;
            private readonly TranslateTransform _floorAt = new();

            public PileLayer(TranslateTransform shift) { _shift = shift; IsHitTestVisible = false; }

            public void Set(Action<DrawingContext> draw, Geometry floorCap, double floorTop, double floorLeft)
            {
                _draw = draw; _floorCap = floorCap;
                _floorAt.X = floorLeft; _floorAt.Y = floorTop;
            }

            protected override void OnRender(DrawingContext dc)
            {
                dc.PushTransform(_shift);
                _draw?.Invoke(dc);
                if (_floorCap != null)
                {
                    dc.PushTransform(_floorAt);
                    dc.PushTransform(SnowFall.PileShadowShift);
                    dc.DrawGeometry(SnowFall.PileShadow, null, _floorCap);
                    dc.Pop();
                    dc.DrawGeometry(SnowFall.PileFill, SnowFall.PileEdge, _floorCap);
                    dc.Pop();
                }
                dc.Pop();
            }
        }

        /// <summary>Летящие снежинки и бульдозер (делегат из SnowFall).</summary>
        private sealed class FlakeLayer : FrameworkElement
        {
            private readonly TranslateTransform _shift;
            public Action<DrawingContext> Draw;

            public FlakeLayer(TranslateTransform shift) { _shift = shift; IsHitTestVisible = false; }

            protected override void OnRender(DrawingContext dc)
            {
                if (Draw == null) return;
                dc.PushTransform(_shift);
                Draw(dc);
                dc.Pop();
            }
        }

        /// <summary>Комья, сорвавшиеся с окон, и пыль (от ударов и от курсора).</summary>
        private sealed class ClumpLayer : FrameworkElement
        {
            private readonly TranslateTransform _shift;
            private SnowClump[] _clumps;
            private int _count;
            private SnowPuff[] _puffs;
            private int _puffCount;
            private static readonly Brush Snow = MakeSnow(), Shadow = MakeShadow();
            private static readonly Brush Spray = Frozen(new SolidColorBrush(Color.FromArgb(215, 255, 255, 255)));
            private const int PuffLevels = 12;
            private static ImageSource[] _puffSprites;
            private const double PuffBaseR = 2.0, PuffPad = 1.0;   // радиус, под который запечён спрайт, и поля вокруг него

            // 12 уровней прозрачности для пылинок — готовые картинки (мягкий диск), в кадре ничего не создаём: ни кистей, ни геометрий эллипсов;
            // самый слабый уровень почти невидим, пылинка тает без «щелчка»
            private static ImageSource[] PuffSprites()
            {
                if (_puffSprites != null) return _puffSprites;
                var a = new ImageSource[PuffLevels];
                const double scale = 3;
                double size = 2 * (PuffBaseR + PuffPad);
                for (int i = 0; i < a.Length; i++)
                {
                    byte alpha = (byte)(18 + 205 * (i + 1) / PuffLevels);
                    var g = new RadialGradientBrush();
                    g.GradientStops.Add(new GradientStop(Color.FromArgb(alpha, 246, 250, 255), 0));
                    g.GradientStops.Add(new GradientStop(Color.FromArgb(alpha, 246, 250, 255), 0.7));
                    g.GradientStops.Add(new GradientStop(Color.FromArgb(0, 246, 250, 255), 1));
                    g.Freeze();
                    var dv = new DrawingVisual();
                    using (var dc = dv.RenderOpen()) dc.DrawEllipse(g, null, new Point(size / 2, size / 2), PuffBaseR + PuffPad * .6, PuffBaseR + PuffPad * .6);
                    int px = (int)Math.Ceiling(size * scale);
                    var bmp = new RenderTargetBitmap(px, px, 96 * scale, 96 * scale, PixelFormats.Pbgra32);
                    bmp.Render(dv);
                    bmp.Freeze();
                    a[i] = bmp;
                }
                return _puffSprites = a;
            }

            public ClumpLayer(TranslateTransform shift) { _shift = shift; IsHitTestVisible = false; }

            public void Set(SnowClump[] clumps, int count, SnowPuff[] puffs, int puffCount)
            {
                _clumps = clumps; _count = count; _puffs = puffs; _puffCount = puffCount;
            }

            private static Brush MakeSnow()
            {
                var b = new RadialGradientBrush();
                b.GradientStops.Add(new GradientStop(Color.FromArgb(255, 255, 255, 255), 0));
                b.GradientStops.Add(new GradientStop(Color.FromArgb(235, 255, 255, 255), 0.6));
                b.GradientStops.Add(new GradientStop(Color.FromArgb(0, 0xEE, 0xF4, 0xFF), 1));
                b.Freeze();
                return b;
            }

            private static Brush MakeShadow()
            {
                var b = new RadialGradientBrush(Color.FromArgb(50, 0, 0, 0), Color.FromArgb(0, 0, 0, 0));
                b.Freeze();
                return b;
            }

            protected override void OnRender(DrawingContext dc)
            {
                dc.PushTransform(_shift);
                if (_puffs != null && _puffCount > 0)
                {
                    var spr = PuffSprites();
                    for (int i = 0; i < _puffCount && i < _puffs.Length; i++)
                    {
                        ref var p = ref _puffs[i];
                        double t = p.Age / p.Life;
                        // плавное угасание: к концу жизни пылинка почти прозрачна, растёт и расползается
                        int lvl = Math.Clamp((int)((1 - t) * (1 - t) * PuffLevels), 0, PuffLevels - 1);
                        double r = p.R * (1 + .9 * t);
                        double sz = r / PuffBaseR * (PuffBaseR + PuffPad);   // половина стороны спрайта при радиусе r
                        dc.DrawImage(spr[lvl], new Rect(p.X - sz, p.Y - sz, 2 * sz, 2 * sz));
                    }
                }
                if (_clumps != null)
                    for (int i = 0; i < _count && i < _clumps.Length; i++)
                    {
                        ref var c = ref _clumps[i];
                        // мелкие брызги — тонкие точки без тени
                        if (c.R < .95) { dc.DrawEllipse(Spray, null, new Point(c.X, c.Y), c.R, c.R); continue; }
                        // мягкая тень под комом — его видно и на белом окне
                        dc.DrawEllipse(Shadow, null, new Point(c.X, c.Y + .7), c.R + 1.1, c.R + 1.1);
                        // ком — не идеальный круг: слегка сплюснут и с бугорком сбоку
                        dc.DrawEllipse(Snow, null, new Point(c.X, c.Y), c.R * (1 + .22 * c.Sq), c.R * (1 - .18 * c.Sq));
                        if (c.R >= 1.4)
                            dc.DrawEllipse(Snow, null, new Point(c.X + c.Sx * c.R * .55, c.Y + c.Sy * c.R * .4), c.R * .62, c.R * .62);
                    }
                dc.Pop();
            }
        }
    }
}
