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
    /// 1) «Гирлянда» — тёплые лампочки на тонком проводе вдоль нижнего края и углов, провод провисает между креплениями,
    ///    лампочки мерцают волнами (у каждой своя фаза), свечение — заранее запечённые радиальные спрайты;
    /// 2) «Край танцует под музыку» — нижний край острова превращается в мягкую волнистую линию (округлые выпуклости до 5 px),
    ///    которая бежит вбок и дышит в такт громкости; в цвете острова, так что читается как сам край.
    /// Рисует только пока виден (подписка на <see cref="FrameClock"/> снимается), без выделений памяти в кадре.
    /// </summary>
    public sealed class IslandFx : FrameworkElement
    {
        public const double Pad = 14;      // запас под островом для лампочек и выпуклостей
        private const double Out = 1.2;    // провод идёт на столько снаружи контура
        private const double Lead = 10;    // «хвостики» провода вверх по бокам
        private const double Span = 42;    // расстояние между креплениями
        private const double Sag = 4.5;    // провисание провода
        private const int MaxPts = 900;

        // ---- принудительные режимы для записи видео (Bench) ----
        public static bool ForceGarland, ForceBeat;
        public static double FakeBpm;      // > 0 — вместо звука ритм с таким темпом
        /// <summary>Танцующий край сейчас рисуется — жидкий край со спектром на это время молчит.</summary>
        public static bool DanceOn { get; private set; }

        private FrameworkElement _island;
        private bool _garland, _dance, _subscribed;
        private readonly DispatcherTimer _season = new() { Interval = TimeSpan.FromSeconds(30) };

        // ---- гирлянда: раскладка (пересчитывается только при смене размера) ----
        private double _lw, _lh, _lr;
        private readonly Point[] _wire = new Point[MaxPts];
        private int _wireN;
        private Geometry _wireGeo;
        private readonly Point[] _anch = new Point[64];
        private int _anchN;
        private readonly double[] _bx = new double[256], _by = new double[256], _bph = new double[256];
        private int _bn;

        // ---- спрайты и кисти ----
        private static readonly Color[] Palette =
        {
            Color.FromRgb(0xFF, 0x3B, 0x3B), Color.FromRgb(0xFF, 0xC2, 0x4A), Color.FromRgb(0x3D, 0xDC, 0x6E),
            Color.FromRgb(0x3F, 0x9B, 0xFF), Color.FromRgb(0xFF, 0x5F, 0xB8),
        };
        private static ImageSource[] _glow;
        private static Brush[] _lit, _dim;
        private static Pen _wirePen;
        private static Brush _socket, _spark, _anchorBrush;

        // ---- анимация ----
        private double _t, _gAcc, _pollAcc, _wave1, _wave2, _level, _target, _ref, _beatT;
        private bool _playing;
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
            if (Math.Abs(Width - w) > 0.01 || double.IsNaN(Width)) Width = w;
            if (Math.Abs(Height - (h + Pad)) > 0.01 || double.IsNaN(Height)) Height = h + Pad;
            InvalidateVisual();
        }

        /// <summary>Перечитать настройки (зимний сезон, переключатели) и включить/выключить эффекты.</summary>
        public void Refresh()
        {
            var s = AppSettings.Current;
            var d = DateTime.Today;
            bool season = d.Month == 12 || (d.Month == 1 && d.Day <= 14);
            var mode = s.Garland ?? "auto";
            _garland = ForceGarland || mode == "on" || (mode == "auto" && season);
            _dance = ForceBeat || s.EdgeDance;
            GarlandReason = ForceGarland ? "включена принудительно" : mode == "off" ? "гирлянда выключена" : mode == "on" ? "горит всегда"
                : season ? "горит — зима (1 декабря – 14 января)" : "не горит — не сезон";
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

            if (_dance)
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
                _level += (_target - _level) * FrameClock.Lerp(_target > _level ? 0.7 : 0.16);
                if (_level < 0.004) _level = 0;
                _wave1 += dt * (1.1 + _level * 2.2);
                _wave2 += dt * (0.7 + _level * 1.3);
                bool on = _playing || (ForceBeat && FakeBpm > 0);
                DanceOn = on;
                if (on || _bumpAmp > 0.02) { _bumpAmp = _level * 5; redraw = true; }
            }

            if (_garland) { _gAcc += dt; if (_gAcc >= 1.0 / 30) { _gAcc = 0; redraw = true; } }
            if (redraw) InvalidateVisual();
        }

        // ====================================================================================== рисование

        protected override void OnRender(DrawingContext dc)
        {
            if (_island is not Border isl) return;
            double w = isl.ActualWidth, h = isl.ActualHeight;
            if (w < 40 || h < 10) return;
            double r = Math.Min(isl.CornerRadius.BottomLeft, Math.Min(w, h) / 2);

            if (_dance && DanceOn && _bumpAmp > 0.15) DrawBumps(dc, isl, w, h, r);
            if (_garland) DrawGarland(dc, w, h, r);
        }

        // ---------------------------------------------------------------------- танцующий край

        private void DrawBumps(DrawingContext dc, Border isl, double w, double h, double r)
        {
            double x0 = r, x1 = w - r, len = x1 - x0;
            if (len < 20) return;
            int n = (int)Math.Clamp(len / 2.5, 8, 260);
            if (_bump == null || n != _bumpN) BuildBump(n);

            double env = Math.Min(16, len / 2);
            const double k1 = 2 * Math.PI / 21, k2 = 2 * Math.PI / 34, k3 = 2 * Math.PI / 130;
            _bumpFig.StartPoint = new Point(x0, h - 0.4);
            _bumpSegs[0].Point = new Point(x0, h);
            for (int i = 0; i <= n; i++)
            {
                double x = x0 + len * i / n;
                double a = 0.5 + 0.5 * Math.Sin(x * k1 - _wave1 * 2.6);
                double b = 0.5 + 0.5 * Math.Sin(x * k2 + _wave2 * 2.0);
                double c = 0.55 + 0.45 * Math.Sin(x * k3 - _wave2 * 0.9);        // медленная «огибающая»: громкие и тихие участки
                double g = 0.62 * a + 0.38 * b;
                g = g * g * (3 - 2 * g) * c;                                     // округлые бугры
                double e = Math.Min(Math.Min(x - x0, x1 - x), env) / env;         // у углов плавно сводим к нулю
                e = e * e * (3 - 2 * e);
                _bumpSegs[i + 1].Point = new Point(x, h + _bumpAmp * g * e);
            }
            _bumpSegs[n + 2].Point = new Point(x1, h - 0.4);

            var fill = isl.Background ?? Brushes.Black;
            _bumpPen ??= new Pen(new SolidColorBrush(Color.FromRgb(0x23, 0x23, 0x2A)), 1);
            dc.DrawGeometry(fill, _bumpPen, _bump);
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

        private static void EnsureResources()
        {
            if (_glow != null) return;
            var glow = new ImageSource[Palette.Length];
            var lit = new Brush[Palette.Length];
            var dim = new Brush[Palette.Length];
            for (int i = 0; i < Palette.Length; i++)
            {
                var c = Palette[i];
                // спрайт свечения: 24×24 DIP при 2x плотности; запекается один раз
                var vis = new DrawingVisual();
                using (var d = vis.RenderOpen())
                {
                    var br = new RadialGradientBrush();
                    br.GradientStops.Add(new GradientStop(Color.FromArgb(235, c.R, c.G, c.B), 0));
                    br.GradientStops.Add(new GradientStop(Color.FromArgb(120, c.R, c.G, c.B), 0.28));
                    br.GradientStops.Add(new GradientStop(Color.FromArgb(40, c.R, c.G, c.B), 0.6));
                    br.GradientStops.Add(new GradientStop(Color.FromArgb(0, c.R, c.G, c.B), 1));
                    d.DrawRectangle(br, null, new Rect(0, 0, 24, 24));
                }
                var rtb = new RenderTargetBitmap(48, 48, 192, 192, PixelFormats.Pbgra32);
                rtb.Render(vis); rtb.Freeze();
                glow[i] = rtb;
                var lb = new SolidColorBrush(Color.FromRgb((byte)(c.R + (255 - c.R) * 0.35), (byte)(c.G + (255 - c.G) * 0.35), (byte)(c.B + (255 - c.B) * 0.35))); lb.Freeze();
                var db = new SolidColorBrush(Color.FromRgb((byte)(c.R * 0.32), (byte)(c.G * 0.32), (byte)(c.B * 0.32))); db.Freeze();
                lit[i] = lb; dim[i] = db;
            }
            var wb = new SolidColorBrush(Color.FromRgb(0x2B, 0x2B, 0x31)); wb.Freeze();
            var wp = new Pen(wb, 1.1) { StartLineCap = PenLineCap.Round, EndLineCap = PenLineCap.Round, LineJoin = PenLineJoin.Round }; wp.Freeze();
            var ab = new SolidColorBrush(Color.FromRgb(0x3A, 0x3A, 0x42)); ab.Freeze();
            var sk = new SolidColorBrush(Color.FromRgb(0x22, 0x22, 0x27)); sk.Freeze();
            var sp = new SolidColorBrush(Color.FromArgb(200, 255, 255, 255)); sp.Freeze();
            _lit = lit; _dim = dim; _wirePen = wp; _anchorBrush = ab; _socket = sk; _spark = sp;
            _glow = glow; // последним: по нему судим о готовности
        }

        /// <summary>Точка контура (снаружи острова) по длине дуги s и внешняя нормаль.</summary>
        private static void PointAt(double s, double w, double h, double r, double lead, double bottom, double arc, out double x, out double y, out double ny)
        {
            double R = r + Out;
            if (s < lead) { x = -Out; y = h - r - lead + s; ny = 0; return; }
            s -= lead;
            if (s < arc)
            {
                // от левой стороны (θ = π) к низу (θ = π/2); экранная ось y вниз
                double th = Math.PI - (s / Math.Max(arc, 1e-6)) * (Math.PI / 2);
                double nx = Math.Cos(th); ny = Math.Sin(th);
                x = r + R * nx; y = h - r + R * ny; return;
            }
            s -= arc;
            if (s < bottom) { x = r + s; y = h + Out; ny = 1; return; }
            s -= bottom;
            if (s < arc)
            {
                double th = Math.PI / 2 - (s / Math.Max(arc, 1e-6)) * (Math.PI / 2);
                double nx = Math.Cos(th); ny = Math.Sin(th);
                x = w - r + R * nx; y = h - r + R * ny; return;
            }
            s -= arc;
            x = w + Out; y = h - r - s; ny = 0;
        }

        private void Layout(double w, double h, double r)
        {
            _lw = w; _lh = h; _lr = r;
            double lead = Math.Max(0, Math.Min(Lead, h - r));
            double bottom = Math.Max(0, w - 2 * r);
            double arc = (r + Out) * Math.PI / 2;
            double total = lead * 2 + arc * 2 + bottom;
            double mid = total - 2 * lead;
            int spans = Math.Clamp((int)Math.Round(mid / Span), 2, 60);
            double span = mid / spans;

            // провод: точки каждые ≈2 px, внутри пролёта опускаем вниз по параболе (только там, где контур смотрит вниз)
            int n = (int)Math.Min(MaxPts - 1, Math.Max(8, Math.Ceiling(total / 2)));
            _wireN = n + 1;
            for (int i = 0; i <= n; i++)
            {
                double s = total * i / n;
                PointAt(s, w, h, r, lead, bottom, arc, out double x, out double y, out double ny);
                _wire[i] = new Point(x, y + Droop(s - lead, span, mid) * Math.Max(0, ny));
            }
            var g = new StreamGeometry();
            using (var c = g.Open())
            {
                c.BeginFigure(_wire[0], false, false);
                for (int i = 1; i < _wireN; i++) c.LineTo(_wire[i], true, true);
            }
            g.Freeze(); _wireGeo = g;

            _anchN = 0;
            for (int k = 0; k <= spans && _anchN < _anch.Length; k++)
            {
                PointAt(lead + k * span, w, h, r, lead, bottom, arc, out double x, out double y, out _);
                _anch[_anchN++] = new Point(x, y);
            }

            _bn = 0;
            const int per = 3;
            for (int k = 0; k < spans * per && _bn < _bx.Length; k++)
            {
                double s = lead + (k + 0.5) * span / per;
                PointAt(s, w, h, r, lead, bottom, arc, out double x, out double y, out double ny);
                y += Droop(s - lead, span, mid) * Math.Max(0, ny);
                _bx[_bn] = x; _by[_bn] = y + 3.2; // свешивается вниз от провода
                _bph[_bn] = ((k * 0.6180339887) % 1.0) * 6.2831853 * 0.55; // своя фаза мерцания
                _bn++;
            }
        }

        private static double Droop(double s, double span, double mid)
        {
            if (s <= 0 || s >= mid) return 0;
            double u = (s % span) / span;
            return Sag * 4 * u * (1 - u);
        }

        private void DrawGarland(DrawingContext dc, double w, double h, double r)
        {
            EnsureResources();
            if (_wireGeo == null || Math.Abs(w - _lw) > 0.01 || Math.Abs(h - _lh) > 0.01 || Math.Abs(r - _lr) > 0.01) Layout(w, h, r);

            dc.DrawGeometry(null, _wirePen, _wireGeo);
            for (int i = 0; i < _anchN; i++) dc.DrawEllipse(_anchorBrush, null, _anch[i], 1.5, 1.5);

            double wt = _t * 2.3;
            for (int i = 0; i < _bn; i++)
            {
                int ci = i % Palette.Length;
                double x = _bx[i], y = _by[i];
                // мерцание: бегущая вдоль провода волна + своя фаза; полностью не гаснет
                double tw = 0.5 + 0.5 * Math.Sin(wt - x * 0.035 + _bph[i]);
                tw = 0.28 + 0.72 * tw * tw * (3 - 2 * tw);
                dc.DrawRoundedRectangle(_socket, null, new Rect(x - 1.5, y - 4.6, 3, 2.6), 0.8, 0.8); // цоколь
                dc.DrawEllipse(_dim[ci], null, new Point(x, y), 2.3, 3.0);                             // погасшее стекло
                dc.PushOpacity(tw);
                dc.DrawImage(_glow[ci], new Rect(x - 12, y - 12, 24, 24));                              // свечение
                dc.DrawEllipse(_lit[ci], null, new Point(x, y), 2.3, 3.0);                              // горящая лампочка
                dc.DrawEllipse(_spark, null, new Point(x - 0.6, y - 1.0), 0.7, 0.9);                    // блик
                dc.Pop();
            }
        }
    }
}
