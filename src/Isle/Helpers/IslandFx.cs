using System;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Threading;
using Isle.Services;

namespace Isle.Helpers
{
    /// <summary>
    /// Декор контура острова (рисуется поверх острова, клики пропускает; влезает за нижний край на <see cref="Pad"/> px):
    /// 1) «Гирлянда» — лампочки на тонком проводе по боковым и нижнему краю (верх прижат к краю экрана — там её нет),
    ///    провод провисает между креплениями; режимы: мигает / волна яркости вдоль провода / под музыку (по уровню звука);
    ///    при танцующем крае провод и лампочки гнутся вместе с деформированным контуром;
    /// 2) «Край танцует под музыку» — нижний край острова превращается в мягкую волнистую линию (округлые выпуклости до 5 px),
    ///    которая бежит вбок и дышит в такт громкости; в цвете острова, так что читается как сам край.
    /// Рисует только пока виден (подписка на <see cref="FrameClock"/> снимается), без выделений памяти в кадре.
    /// </summary>
    public sealed class IslandFx : FrameworkElement
    {
        public const double Pad = 14;      // запас под островом для лампочек и выпуклостей
        private const double Inset = 2.4;  // провод идёт по контуру чуть внутри острова (верх прижат к краю экрана)
        private const double Span = 30;    // примерное расстояние между креплениями (подгоняется под длину стороны)
        private const double SagMax = 4;   // наибольшее провисание
        private const double BulbStep = 12; // примерный шаг лампочек вдоль провода
        private const double GlowSize = 22;
        private const int MaxPts = 2400;

        // ---- принудительные режимы для записи видео (Bench) ----
        public static bool ForceGarland, ForceBeat;
        /// <summary>Смещение нижнего края вниз в точке x (от LiquidEdge) и «край сейчас вытянут».</summary>
        public Func<double, double> EdgeDepth { get; set; }
        public Func<bool> EdgeMoving { get; set; }
        private bool _edgeWasMoving;
        /// <summary>Режим гирлянды при ForceGarland: «blink»/«wave»/«music»; null — как в настройках (а если там «off» — «blink»).</summary>
        public static string ForceGarlandMode;
        public static double FakeBpm;      // > 0 — вместо звука ритм с таким темпом
        /// <summary>Танцующий край сейчас рисуется — жидкий край со спектром на это время молчит.</summary>
        public static bool DanceOn { get; private set; }

        /// <summary>Остров рисует процессор (идёт игра): у раскрытой панели лампочки горят ровно, без мигания.</summary>
        public static bool Calm { get; set; }
        private const double Settle = 0.12;

        private double _stillFor = 1; // секунд с последней смены размера

        private FrameworkElement _island;
        private bool _garland, _dance, _subscribed;
        private string _gMode = "blink";
        private readonly DispatcherTimer _season = new() { Interval = TimeSpan.FromSeconds(30) };

        // ---- гирлянда: раскладка (пересчитывается только при смене размера) ----
        private double _lw, _lh, _lr;
        private readonly Point[] _wire = new Point[MaxPts];   // провод без деформации края
        private readonly Point[] _anchB = new Point[256];     // крепления без деформации
        private int _wireN;
        private readonly Point[] _anch = new Point[256];
        private int _anchN;
        private const double TopY = 1.5;                       // провод стартует чуть ниже верха экрана
        private readonly double[] _bx = new double[640], _by = new double[640], _bph = new double[640], _bs = new double[640];
        private readonly int[] _bci = new int[640];
        private int _bn;

        // ---- спрайты и кисти ----
        private static readonly Color[] Palette =
        {
            Color.FromRgb(0xFF, 0x3B, 0x3B), Color.FromRgb(0xFF, 0xC2, 0x4A), Color.FromRgb(0x3D, 0xDC, 0x6E),
            Color.FromRgb(0x3F, 0x9B, 0xFF), Color.FromRgb(0xFF, 0x5F, 0xB8),
        };
        private const int Levels = 12;                 // уровней яркости лампочки в кеше спрайтов
        private static ImageSource[][] _sprites;        // [цвет][уровень]: цоколь + стекло + свечение + блик, запечены заранее
        private static double _spriteScale;             // плотность пикселей, под которую запечены спрайты
        private static Pen _wirePen, _starPen;
        private static Brush _anchorBrush;
        private readonly double[] _ba = new double[640]; // частота мерцания каждой лампочки (по детерминированному хэшу индекса)

        // ---- анимация ----
        private double _t, _gAcc, _moveUntil, _avg; private int _hits; private bool _armed = true;
        private double _pollAcc, _wave1, _wave2, _level, _target, _ref, _beatT;
        private bool _playing;
        private double _silentFor = 999; // сколько секунд музыка не играет (режим «под музыку»)
        private PathGeometry _bump;
        private PathFigure _bumpFig;
        private LineSegment[] _bumpSegs = Array.Empty<LineSegment>();
        private int _bumpN;
        private double _bumpAmp;
        private Pen _bumpPen;

        public IslandFx()
        {
            IsHitTestVisible = false;
            IsVisibleChanged += (_, __) => UpdateSubscription();
            Unloaded += (_, __) => { _season.Stop(); Unsub(); };
            Loaded += (_, __) => { _season.Start(); Refresh(); };
            _season.Tick += (_, __) => Refresh();
        }

        /// <summary>Привязка к острову: следует за его размером, берёт цвет фона и скругление.</summary>
        public void Attach(Border island)
        {
            _island = island;
            island.SizeChanged += (_, __) => FitSize();
            FitSize();
        }

        private void FitSize()
        {
            if (_island == null) return;
            double w = _island.ActualWidth, h = _island.ActualHeight;
            if (w <= 0 || h <= 0) return;
            // гасим только у большой панели: маленькая чёлка чуть растёт под курсором, и гирлянда там мигала бы при каждом наведении
            _stillFor = Calm && h > 120 ? 0 : Settle;
            if (Math.Abs(Width - w) > 0.01 || double.IsNaN(Width)) Width = w;
            if (Math.Abs(Height - (h + Pad)) > 0.01 || double.IsNaN(Height)) Height = h + Pad;
            InvalidateVisual();
        }

        /// <summary>Перечитать настройки (зимний сезон, переключатели) и включить/выключить эффекты.</summary>
        public void Refresh()
        {
            var s = AppSettings.Current;
            var d = DateTime.Today;
            var mode = s.GarlandMode ?? "blink";
            if (mode != "blink" && mode != "wave" && mode != "music" && mode != "off") mode = "blink";
            bool holiday = AppSettings.HolidayActive(d); // «Новый год на острове»: по датам / всегда / нет
            _garland = ForceGarland || (mode != "off" && holiday);
            _gMode = ForceGarland ? (ForceGarlandMode ?? (mode == "off" ? "blink" : mode)) : mode;
            _dance = false; // старый «волновой» край убран: край тянет эквалайзер (LiquidEdge), гирлянда гнётся по нему
            var wm = s.WinterSnow ?? "auto";
            GarlandReason = ForceGarland ? "включена принудительно" : mode == "off" ? "гирлянда выключена" : wm == "off" ? "не горит — праздники выключены"
                : wm == "on" ? "горит всегда" : holiday ? "горит — сезон (" + AppSettings.SeasonText() + ")" : "не горит — не сезон";
            UpdateSubscription();
            InvalidateVisual();
        }

        /// <summary>Почему гирлянда горит или нет — для подписи в настройках.</summary>
        public string GarlandReason { get; private set; } = "";

        private void UpdateSubscription()
        {
            bool want = (_garland || _dance) && IsVisible;
            if (want) { if (!_subscribed) { _subscribed = true; FrameClock.Tick += OnFrame; } }
            else { Unsub(); DanceOn = false; _level = 0; _bumpAmp = 0; }
        }

        private void Unsub() { if (!_subscribed) return; _subscribed = false; FrameClock.Tick -= OnFrame; }

        // ====================================================================================== кадр

        private void OnFrame(double dt)
        {
            if (FrameClock.Hidden) return;
            _t += dt;
            bool redraw = false;
            // процессорная отрисовка: гирлянда гаснет, пока остров меняет размер, и зажигается, как только он встал
            if (_stillFor < Settle && (_stillFor += dt) >= Settle) redraw = true;

            bool music = _garland && _gMode == "music";
            if (_dance || music)
            {
                _pollAcc += dt; _beatT += dt;
                if (FakeBpm > 0 && ForceBeat)
                {
                    _playing = true;
                    double per = 60.0 / FakeBpm, ph = (_beatT % per) / per; // 0..1 внутри такта
                    // удар: резкий всплеск и спад, плюс слабая «доля» на середине такта
                    _target = Math.Min(1, Math.Exp(-ph * 5.5) + 0.35 * Math.Exp(-Math.Abs(ph - 0.5) * 14) + 0.08);
                }
                else if (_pollAcc >= 0.03)
                {
                    // состояние «играет» и пик системного звука опрашиваем реже, чем идут кадры
                    _pollAcc = 0;
                    var m = AppHost.Media?.Current;
                    _playing = m != null && m.HasSession && m.IsPlaying;
                    if (_playing)
                    {
                        double pk = AppHost.Audio?.Peak ?? 0;
                        // автоусиление: громкость относительно недавнего пика (≈3 с), чтобы не зависеть от системной громкости
                        _ref = Math.Max(pk, _ref * 0.985);
                        double norm = pk / Math.Max(_ref, 0.02);
                        _target = pk < 0.003 ? 0 : Math.Clamp(norm * norm * 1.05, 0, 1);
                    }
                    else { _target = 0; _ref *= 0.9; }
                }
                // огибающая: быстрая атака (τ = 25 мс), мягкий спад (τ = 160 мс)
                _level += (_target - _level) * (1 - Math.Exp(-dt / (_target > _level ? 0.025 : 0.16)));
                if (_level < 0.004) _level = 0;
                // детектор ударов: уровень заметно выше недавнего среднего; «взводится» снова, когда уровень упал ниже 0,2
                _avg += (_level - _avg) * (1 - Math.Exp(-dt / 0.45));
                if (_armed && _level - _avg > 0.18) { _hits++; _armed = false; }
                else if (!_armed && _level < 0.2) _armed = true;
                bool on = _playing || (ForceBeat && FakeBpm > 0);
                _silentFor = on ? 0 : _silentFor + dt;
                if (_dance)
                {
                    _wave1 += dt * (1.1 + _level * 2.2);
                    _wave2 += dt * (0.7 + _level * 1.3);
                    DanceOn = on;
                    if (on || _bumpAmp > 0.02) { _bumpAmp = _level * 5; redraw = true; }
                }
            }
            else if (DanceOn) { DanceOn = false; _bumpAmp = 0; }

            if (_garland)
            {
                // адаптивная частота: край тянется — каждый кадр (≥ 16 мс) и ещё 400 мс после; под музыку 33 мс; в покое 50 мс
                bool moving = EdgeMoving?.Invoke() ?? false;
                if (moving) { _moveUntil = _t + 0.4; FrameClock.MarkActive(); }
                bool active = moving || _t < _moveUntil;
                bool musicNow = music && (_playing || (ForceBeat && FakeBpm > 0));
                double interval = active ? 16 : musicNow ? 33 : 50;
                // каждое мигание перерисовывает весь прямоугольник гирлянды — у раскрытой панели это вся панель; процессору дорого
                if (!(Calm && ActualHeight > 120) && FrameClock.Due(ref _gAcc, dt, interval)) redraw = true;
                _edgeWasMoving = moving;
            }
            if (redraw) InvalidateVisual();
        }

        // ====================================================================================== рисование

        protected override void OnRender(DrawingContext dc)
        {
            if (_island is not Border isl) return;
            double w = isl.ActualWidth, h = isl.ActualHeight;
            if (w < 40 || h < 10) return;
            double r = Math.Min(isl.CornerRadius.BottomLeft, Math.Min(w, h) / 2);

            bool bend = EdgeDepth != null && (EdgeMoving?.Invoke() ?? false);
            if (_garland && !(Calm && _stillFor < Settle)) DrawGarland(dc, w, h, r, bend);
        }

        // ---------------------------------------------------------------------- танцующий край

        private void DrawBumps(DrawingContext dc, Border isl, double w, double h, double r)
        {
            double x0 = r, x1 = w - r, len = x1 - x0;
            if (len < 20) return;
            int n = (int)Math.Clamp(len / 2.5, 8, 260);
            if (_bump == null || n != _bumpN) BuildBump(n);

            _bumpFig.StartPoint = new Point(x0, h - 0.4);
            _bumpSegs[0].Point = new Point(x0, h);
            for (int i = 0; i <= n; i++)
            {
                double x = x0 + len * i / n;
                _bumpSegs[i + 1].Point = new Point(x, h + BumpOff(x, x0, x1));
            }
            _bumpSegs[n + 2].Point = new Point(x1, h - 0.4);

            var fill = isl.Background ?? Brushes.Black;
            _bumpPen ??= new Pen(new SolidColorBrush(Color.FromRgb(0x23, 0x23, 0x2A)), 1);
            dc.DrawGeometry(fill, _bumpPen, _bump);
        }

        /// <summary>Смещение нижнего края вниз в точке x (px): одна функция и для края, и для гирлянды — гнутся вместе.</summary>
        private double BumpOff(double x, double x0, double x1)
        {
            if (EdgeDepth != null) return EdgeDepth(x);
            const double k1 = 2 * Math.PI / 21, k2 = 2 * Math.PI / 34, k3 = 2 * Math.PI / 130;
            double env = Math.Min(16, (x1 - x0) / 2);
            if (env <= 0 || x <= x0 || x >= x1) return 0;
            double a = 0.5 + 0.5 * Math.Sin(x * k1 - _wave1 * 2.6);
            double b = 0.5 + 0.5 * Math.Sin(x * k2 + _wave2 * 2.0);
            double c = 0.55 + 0.45 * Math.Sin(x * k3 - _wave2 * 0.9);        // медленная «огибающая»: громкие и тихие участки
            double g = 0.62 * a + 0.38 * b;
            g = g * g * (3 - 2 * g) * c;                                     // округлые бугры
            double e = Math.Min(Math.Min(x - x0, x1 - x), env) / env;         // у углов плавно сводим к нулю
            e = e * e * (3 - 2 * e);
            return _bumpAmp * g * e;
        }

        private void BuildBump(int n)
        {
            _bumpN = n;
            _bumpSegs = new LineSegment[n + 3];
            _bumpFig = new PathFigure { IsClosed = false, IsFilled = true };
            for (int i = 0; i < _bumpSegs.Length; i++)
            {
                // первая и последняя «стенки» без обводки, сама волна — с обводкой
                _bumpSegs[i] = new LineSegment(new Point(), i != 0 && i != _bumpSegs.Length - 1);
                _bumpFig.Segments.Add(_bumpSegs[i]);
            }
            _bump = new PathGeometry();
            _bump.Figures.Add(_bumpFig);
        }

        // ---------------------------------------------------------------------- гирлянда

        private static void EnsureResources(double scale)
        {
            if (_sprites != null && Math.Abs(_spriteScale - scale) < 0.001) return;
            var all = new ImageSource[Palette.Length][];
            int px = (int)Math.Ceiling(GlowSize * scale);
            double dpi = 96.0 * px / GlowSize;
            double cx = GlowSize / 2, cy = GlowSize / 2;
            for (int i = 0; i < Palette.Length; i++)
            {
                var c = Palette[i];
                var lit = new SolidColorBrush(Color.FromRgb((byte)(c.R + (255 - c.R) * 0.4), (byte)(c.G + (255 - c.G) * 0.4), (byte)(c.B + (255 - c.B) * 0.4))); lit.Freeze();
                var dim = new SolidColorBrush(Color.FromRgb((byte)(c.R * 0.3), (byte)(c.G * 0.3), (byte)(c.B * 0.3))); dim.Freeze();
                var cap = new SolidColorBrush(Color.FromRgb((byte)(0x24 + c.R * 0.08), (byte)(0x24 + c.G * 0.08), (byte)(0x28 + c.B * 0.08))); cap.Freeze();
                var gl = new RadialGradientBrush();
                gl.GradientStops.Add(new GradientStop(Color.FromArgb(215, c.R, c.G, c.B), 0));
                gl.GradientStops.Add(new GradientStop(Color.FromArgb(105, c.R, c.G, c.B), 0.26));
                gl.GradientStops.Add(new GradientStop(Color.FromArgb(34, c.R, c.G, c.B), 0.58));
                gl.GradientStops.Add(new GradientStop(Color.FromArgb(0, c.R, c.G, c.B), 1));
                gl.Freeze();
                var spark = new SolidColorBrush(Color.FromArgb(210, 255, 255, 255)); spark.Freeze();
                var row = new ImageSource[Levels];
                for (int l = 0; l < Levels; l++)
                {
                    var vis = new DrawingVisual();
                    using (var d = vis.RenderOpen())
                    {
                        d.DrawRoundedRectangle(cap, null, new Rect(cx - 1.25, cy - 3.9, 2.5, 2.1), 0.6, 0.6); // цоколь
                        d.DrawEllipse(dim, null, new Point(cx, cy), 1.9, 2.5);                               // погасшее стекло
                        if (l > 0)
                        {
                            d.PushOpacity(l / (double)(Levels - 1));
                            d.DrawRectangle(gl, null, new Rect(0, 0, GlowSize, GlowSize));                   // свечение
                            d.DrawEllipse(lit, null, new Point(cx, cy), 1.9, 2.5);                          // горящее стекло
                            d.DrawEllipse(spark, null, new Point(cx - 0.5, cy - 0.8), 0.55, 0.8);            // блик
                            d.Pop();
                        }
                    }
                    var rtb = new RenderTargetBitmap(px, px, dpi, dpi, PixelFormats.Pbgra32);
                    rtb.Render(vis); rtb.Freeze();
                    row[l] = rtb;
                }
                all[i] = row;
            }
            if (_wirePen == null)
            {
                // провод: тёмно-зелёный с серым оттенком, ~40% непрозрачности — виден и на чёрном, и на светлом фоне
                var wb = new SolidColorBrush(Color.FromArgb(104, 0x6E, 0x9C, 0x7E)); wb.Freeze();
                var wp = new Pen(wb, 1.2) { StartLineCap = PenLineCap.Round, EndLineCap = PenLineCap.Round, LineJoin = PenLineJoin.Round }; wp.Freeze();
                var ab = new SolidColorBrush(Color.FromArgb(150, 0x7E, 0xA8, 0x8A)); ab.Freeze();
                var sb = new SolidColorBrush(Color.FromArgb(235, 255, 255, 255)); sb.Freeze();
                var stp = new Pen(sb, 0.8) { StartLineCap = PenLineCap.Round, EndLineCap = PenLineCap.Round }; stp.Freeze();
                _anchorBrush = ab; _starPen = stp; _wirePen = wp;
            }
            _spriteScale = scale;
            _sprites = all; // последним: по нему судим о готовности
        }

        /// <summary>Провисание цепной линии: 0 в точках крепления (u = 0 и 1), 1 посередине.</summary>
        private static double Cat(double u)
        {
            const double a = 1.7;
            return (Math.Cosh(a) - Math.Cosh(a * (2 * u - 1))) / (Math.Cosh(a) - 1);
        }

        private int _nextColor;

        /// <summary>Длина участка контура: 0 — правый бок (сверху вниз), 1 — низ с углами (справа налево), 2 — левый бок (снизу вверх). Верха нет: он прижат к краю экрана.</summary>
        private double PieceLen(int kind, double w, double h, double r)
        {
            double rin = Math.Max(0, r - Inset);
            return kind switch
            {
                1 => rin * Math.PI + Math.Max(0, w - 2 * r),
                _ => Math.Max(0, h - r - TopY),
            };
        }

        /// <summary>Точка провода без провисания; (dx, dy) — направление провисания (в сторону, где «вниз»).</summary>
        private static void PieceAt(int kind, double s, double w, double h, double r, out double x, out double y, out double dx, out double dy)
        {
            double rin = Math.Max(0, r - Inset);
            switch (kind)
            {
                case 0: x = w - Inset; y = TopY + s; dx = 0.55; dy = 0; return;          // правый бок: чуть наружу — так же, как начало угла (без излома на стыке)
                case 1:
                    {
                        double arc = rin * Math.PI / 2, line = Math.Max(0, w - 2 * r);
                        if (s < arc)
                        {
                            double th = arc <= 0 ? 0 : s / arc * (Math.PI / 2);
                            x = w - r + rin * Math.Cos(th); y = h - r + rin * Math.Sin(th);
                            dx = Math.Cos(th) * 0.55; dy = Math.Sin(th); return;           // угол: плавно от «наружу» к «вниз»
                        }
                        s -= arc;
                        if (s < line) { x = w - r - s; y = h - Inset; dx = 0; dy = 1; return; }
                        s -= line;
                        {
                            double th = arc <= 0 ? Math.PI / 2 : Math.PI / 2 + s / arc * (Math.PI / 2);
                            x = r + rin * Math.Cos(th); y = h - r + rin * Math.Sin(th);
                            dx = Math.Cos(th) * 0.55; dy = Math.Sin(th); return;
                        }
                    }
                default: x = Inset; y = h - r - s; dx = -0.55; dy = 0; return;            // левый бок: чуть наружу, как конец угла
            }
        }

        private readonly int[] _wireEnd = new int[3]; // индекс конца каждого участка провода в _wire
        private Geometry _wireGeoBase;

        private void Layout(double w, double h, double r)
        {
            _lw = w; _lh = h; _lr = r;
            _wireN = 0; _anchN = 0; _bn = 0; _nextColor = 0;
            double dist = 0;                    // пройденный путь вдоль провода — для бегущих волн
            for (int kind = 0; kind < 3; kind++)
            {
                double len = PieceLen(kind, w, h, r);
                if (len < 1) { _wireEnd[kind] = _wireN; continue; }
                // одинаковый шаг креплений по всему периметру: число пролётов подбираем под длину участка
                int spans = Math.Max(1, (int)Math.Round(len / Span));
                double span = len / spans;
                double sag = Math.Clamp(span * 0.13, 1.4, SagMax);
                int n = (int)Math.Max(4, Math.Ceiling(len / 2));
                for (int i = 0; i <= n && _wireN < MaxPts; i++)
                {
                    double s = len * i / n;
                    int k = Math.Min(spans - 1, (int)(s / span));
                    double d = sag * Cat(s / span - k);
                    PieceAt(kind, s, w, h, r, out double x, out double y, out double dx, out double dy);
                    _wire[_wireN++] = new Point(x + dx * d, y + dy * d);
                }
                _wireEnd[kind] = _wireN;
                for (int k = 0; k <= spans && _anchN < _anchB.Length; k++)
                {
                    PieceAt(kind, k * span, w, h, r, out double x, out double y, out _, out _);
                    _anchB[_anchN++] = new Point(x, y);
                }
                // лампочки: равномерный шаг по длине дуги вдоль всего участка (не зависит от пролётов и углов)
                int bulbs = Math.Max(1, (int)Math.Round(len / BulbStep));
                double bstep = len / bulbs;
                for (int j = 0; j < bulbs && _bn < _bx.Length; j++)
                {
                    double s = (j + 0.5) * bstep;
                    int k = Math.Min(spans - 1, (int)(s / span));
                    double u = s / span - k;
                    PieceAt(kind, s, w, h, r, out double x, out double y, out double dx, out double dy);
                    double d = sag * Cat(u);
                    // свешивается вниз от провода; клампим, чтобы стекло и свечение не резались скруглёнными углами и нижним краем
                    _bx[_bn] = Math.Clamp(x + dx * d, 3.6, w - 3.6);
                    _by[_bn] = Math.Min(y + dy * d + 2.4, h - 3.4);
                    _bs[_bn] = dist + s;
                    _bph[_bn] = ((_bn * 0.6180339887) % 1.0) * 6.2831853;
                    double hs = Math.Sin(_bn * 12.9898) * 43758.5453; // детерминированный хэш индекса — у каждой лампочки свой темп мерцания
                    _ba[_bn] = 1.1 + (hs - Math.Floor(hs)) * 1.8;
                    _bci[_bn] = _nextColor++ % Palette.Length;
                    _bn++;
                }
                dist += len;
            }
            _wireGeoBase = null; // геометрия без деформации пересоберётся в DrawGarland
        }

        /// <summary>Провод одной ломаной (три участка подряд — стыки у креплений совпадают); bend — со сдвигом по танцующему краю.</summary>
        private Geometry BuildWire(double x0, double x1, bool bend)
        {
            var g = new StreamGeometry();
            using (var c = g.Open())
            {
                bool first = true;
                for (int i = 0; i < _wireN; i++)
                {
                    var p = _wire[i];
                    if (bend) p.Y += BumpOff(p.X, x0, x1);
                    if (first) { c.BeginFigure(p, false, false); first = false; } else c.LineTo(p, true, true);
                }
            }
            g.Freeze();
            return g;
        }

        /// <summary>Яркость лампочки 0..1 по режиму.</summary>
        private double Bright(int i, double t)
        {
            switch (_gMode)
            {
                case "wave":
                    {
                        // яркая волна бежит вдоль провода, между гребнями лампочки тлеют
                        double v = 0.5 + 0.5 * Math.Sin(t * 4.2 - i * 0.55);
                        return 0.25 + 0.75 * v * v;
                    }
                case "music":
                    {
                        // музыки давно нет (на главной уже буфер обмена вместо плеера) — гирлянда просто мигает, как обычно;
                        // переход плавный: 2 с тишины — ещё тлеет, к 6 с — обычное мигание
                        double idle = Math.Clamp((_silentFor - 2) / 4, 0, 1);
                        if (!_playing && !(ForceBeat && FakeBpm > 0))
                        {
                            double glow = 0.16 + 0.1 * Math.Sin(t * 1.3 + _bs[i] * 0.03);
                            return idle <= 0 ? glow : glow + (Blink(i, t) - glow) * idle;
                        }
                        // громкость по огибающей; рисунок лампочек меняется с каждым ударом
                        return 0.22 + 0.78 * Math.Clamp(_level * (0.7 + 0.3 * Math.Sin(i * 1.3 + _hits * 2.1)), 0, 1);
                    }
                default:
                    return Blink(i, t);
            }
        }

        /// <summary>Обычное мерцание: у каждой лампочки свой темп (хэш индекса) и фаза.</summary>
        private double Blink(int i, double t)
        {
            double v = 0.5 + 0.5 * Math.Sin(t * _ba[i] + _bph[i]);
            return 0.3 + 0.7 * v * v * v;
        }

        private void DrawGarland(DrawingContext dc, double w, double h, double r, bool bend)
        {
            EnsureResources(VisualTreeHelper.GetDpi(this).DpiScaleX);
            if (_wireN == 0 || Math.Abs(w - _lw) > 0.01 || Math.Abs(h - _lh) > 0.01 || Math.Abs(r - _lr) > 0.01) Layout(w, h, r);
            double x0 = r, x1 = w - r;

            // провод: без деформации — запечённая геометрия, при танцующем крае — пересобирается по тому же контуру
            if (bend) dc.DrawGeometry(null, _wirePen, BuildWire(x0, x1, true));
            else dc.DrawGeometry(null, _wirePen, _wireGeoBase ??= BuildWire(x0, x1, false));
            for (int i = 0; i < _anchN; i++)
            {
                var a = _anchB[i];
                if (bend) a.Y += BumpOff(a.X, x0, x1);
                bool end = a.Y < TopY + 0.5; // концы провода у верха экрана — чуть крупнее (скобы)
                dc.DrawEllipse(_anchorBrush, null, a, end ? 2.0 : 1.3, end ? 2.0 : 1.3);
            }

            double t = _t;
            for (int i = 0; i < _bn; i++)
            {
                int ci = _bci[i];
                double x = _bx[i], y = _by[i], ph = _bph[i];
                if (bend) y += BumpOff(x, x0, x1);
                double tw = Bright(i, t);
                // редкая вспышка отдельной лампочки
                double sv = Math.Sin(t * 0.37 + ph * 5.1);
                double spark = (_gMode != "music" || _silentFor > 6) && sv > 0.965 ? (sv - 0.965) / 0.035 : 0;
                if (spark > 0) tw = Math.Min(1, tw + spark * 0.5);

                // вся лампочка — одним готовым спрайтом нужной яркости
                int lv = (int)(Math.Clamp(tw, 0, 1) * (Levels - 1) + 0.5);
                dc.DrawImage(_sprites[ci][lv], new Rect(x - GlowSize / 2, y - GlowSize / 2, GlowSize, GlowSize));
                if (spark > 0)
                {
                    dc.PushOpacity(Math.Min(1, spark));
                    double L = 2.5 + 3.5 * spark;
                    dc.DrawLine(_starPen, new Point(x - L, y), new Point(x + L, y));
                    dc.DrawLine(_starPen, new Point(x, y - L), new Point(x, y + L));
                    dc.Pop();
                }
            }
        }
    }
}
