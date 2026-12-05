using System;
using System.Windows;
using System.Windows.Interop;
using System.Windows.Media;
using Isle.Native;

namespace Isle.Helpers
{
    /// <summary>
    /// Прозрачный слой «сквозь мышь» во всю высоту экрана под островом: на нём летят комья снега, сорвавшиеся с окон
    /// (окно острова ниже своей высоты рисовать не может). Живёт, только пока есть хотя бы один ком.
    /// </summary>
    internal sealed class FallingSnowOverlay : Window
    {
        private readonly ClumpLayer _layer = new();

        public FallingSnowOverlay()
        {
            WindowStyle = WindowStyle.None;
            ResizeMode = ResizeMode.NoResize;
            AllowsTransparency = true;
            Background = Brushes.Transparent;
            ShowInTaskbar = false;
            ShowActivated = false;
            Topmost = true;
            IsHitTestVisible = false;
            Focusable = false;
            Content = _layer;
            SourceInitialized += (_, __) =>
            {
                var hwnd = new WindowInteropHelper(this).Handle;
                const int GwlExStyle = -20;
                const int WsExTransparent = 0x20, WsExToolWindow = 0x80, WsExNoActivate = 0x08000000;
                Win32.SetWindowLong(hwnd, GwlExStyle, Win32.GetWindowLong(hwnd, GwlExStyle) | WsExTransparent | WsExToolWindow | WsExNoActivate);
            };
        }

        /// <summary>Встать поверх окна острова (те же координаты) до низа экрана и перерисовать комья.</summary>
        public void Present(Window source, SnowClump[] clumps, int count, SnowPuff[] puffs, int puffCount,
                            Geometry floorCap, double floorTop, double screenBottom, bool redraw,
                            Action<DrawingContext> topDraw = null, double plowY = double.NaN)
        {
            double w = source.ActualWidth > 0 ? source.ActualWidth : source.Width;
            double h = Math.Max(100, screenBottom);
            // окно-слой прозрачное (layered) — каждый кадр система копирует всю его площадь, поэтому
            // держим его не во весь экран, а только на полосе, где сейчас есть комья, пудра и намёт
            double lo = double.MaxValue, hi = double.MinValue;
            for (int i = 0; i < count && i < clumps.Length; i++) { lo = Math.Min(lo, clumps[i].Y); hi = Math.Max(hi, clumps[i].Y); }
            for (int i = 0; i < puffCount && i < puffs.Length; i++) { lo = Math.Min(lo, puffs[i].Y); hi = Math.Max(hi, puffs[i].Y); }
            if (floorCap != null && !double.IsNaN(floorTop)) { lo = Math.Min(lo, floorTop - 12); hi = Math.Max(hi, floorTop + 4); }
            // бульдозер (ручной вызов вне полноэкранного режима): полоса должна его захватывать
            if (topDraw != null && !double.IsNaN(plowY)) { lo = Math.Min(lo, plowY - 80); hi = Math.Max(hi, plowY + 8); }
            if (lo > hi) { lo = 0; hi = 1; }
            // запас и шаг 96 точек — чтобы окно не меняло размер на каждом кадре
            double top = Math.Clamp(Math.Floor((lo - 40) / 96) * 96, 0, h - 1);
            double bottom = Math.Clamp(Math.Ceiling((hi + 40) / 96) * 96, top + 1, h);
            bool moved = Math.Abs(_layer.Shift.Y + top) > 0.5 || _layer.Shift.X != 0 || _layer.Extra != null;
            _layer.Shift.X = 0;
            _layer.Extra = null;
            _layer.FloorAt.X = 0;
            if (Left != source.Left) Left = source.Left;
            if (Math.Abs(Top - (source.Top + top)) > 0.5) Top = source.Top + top;
            if (Math.Abs(Width - w) > 0.5) Width = w;
            if (Math.Abs(Height - (bottom - top)) > 0.5) Height = bottom - top;
            _layer.Shift.Y = -top;
            if (moved) redraw = true;
            _layer.Top = topDraw;
            _layer.Clumps = clumps;
            _layer.Count = count;
            _layer.Puffs = puffs;
            _layer.PuffCount = puffCount;
            _layer.FloorCap = floorCap;
            _layer.FloorAt.Y = double.IsNaN(floorTop) ? 0 : floorTop;
            bool wasShown = IsVisible;
            if (!wasShown) Show();
            if (redraw || !wasShown) _layer.InvalidateVisual();
        }

        /// <summary>
        /// Режим «снег на весь экран»: окно во весь основной экран, внутри — снежинки и сугробы окон (extra, в координатах
        /// острова) плюс комья/пудра/намёт. Перерисовка только по redraw — пока ничего не двигается, слой не трогаем.
        /// </summary>
        public void PresentFull(Window host, SnowClump[] clumps, int count, SnowPuff[] puffs, int puffCount,
                                Geometry floorCap, double floorTop, double floorLeft, Action<DrawingContext> extra, bool redraw,
                                Action<DrawingContext> topDraw = null)
        {
            double w = SystemParameters.PrimaryScreenWidth, h = SystemParameters.PrimaryScreenHeight;
            if (Left != 0) Left = 0;
            if (Top != 0) Top = 0;
            if (Math.Abs(Width - w) > 0.5) Width = w;
            if (Math.Abs(Height - h) > 0.5) Height = h;
            // координаты снега — от окна острова; слою нужен сдвиг на его положение на экране
            if (Math.Abs(_layer.Shift.X - host.Left) > 0.5 || Math.Abs(_layer.Shift.Y - host.Top) > 0.5)
            {
                _layer.Shift.X = host.Left; _layer.Shift.Y = host.Top; redraw = true;
            }
            _layer.Extra = extra;
            _layer.Top = topDraw;
            _layer.Clumps = clumps;
            _layer.Count = count;
            _layer.Puffs = puffs;
            _layer.PuffCount = puffCount;
            _layer.FloorCap = floorCap;
            _layer.FloorAt.X = floorLeft;
            _layer.FloorAt.Y = double.IsNaN(floorTop) ? 0 : floorTop;
            bool wasShown = IsVisible;
            if (!wasShown) Show();
            if (redraw || !wasShown) _layer.InvalidateVisual();
        }

        private sealed class ClumpLayer : FrameworkElement
        {
            public Action<DrawingContext> Extra;            // снежинки и сугробы окон (полноэкранный режим)
            public Action<DrawingContext> Top;              // бульдозер: поверх сугробов и намёта, под комьями
            public SnowClump[] Clumps;
            public int Count;
            public SnowPuff[] Puffs;
            public int PuffCount;
            public Geometry FloorCap;                       // намёт на панели задач, относительно (0, 0) его кромки
            public readonly TranslateTransform FloorAt = new();
            public readonly TranslateTransform Shift = new();   // слой начинается не с верха экрана
            private static readonly Brush Snow = MakeSnow(), Shadow = MakeShadow();
            private static readonly Brush Spray = Frozen(new SolidColorBrush(Color.FromArgb(215, 255, 255, 255)));
            private static readonly Brush[] PuffBrushes = MakePuffBrushes();

            private static T Frozen<T>(T f) where T : Freezable { f.Freeze(); return f; }

            // 8 уровней прозрачности для пылинок — чтобы не создавать кисти в кадре
            private static Brush[] MakePuffBrushes()
            {
                var a = new Brush[8];
                for (int i = 0; i < a.Length; i++) a[i] = Frozen(new SolidColorBrush(Color.FromArgb((byte)(40 + 200 * (i + 1) / 8), 246, 250, 255)));
                return a;
            }

            public ClumpLayer() => IsHitTestVisible = false;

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
                dc.PushTransform(Shift);
                Extra?.Invoke(dc);
                if (FloorCap != null)
                {
                    dc.PushTransform(FloorAt);
                    dc.PushTransform(SnowFall.PileShadowShift);
                    dc.DrawGeometry(SnowFall.PileShadow, null, FloorCap);
                    dc.Pop();
                    dc.DrawGeometry(SnowFall.PileFill, SnowFall.PileEdge, FloorCap);
                    dc.Pop();
                }
                Top?.Invoke(dc);
                if (Puffs != null)
                    for (int i = 0; i < PuffCount && i < Puffs.Length; i++)
                    {
                        var p = Puffs[i];
                        double t = p.Age / p.Life;
                        int lvl = Math.Clamp((int)((1 - t) * 8), 0, 7);
                        double r = p.R * (1 + .5 * t);
                        dc.DrawEllipse(PuffBrushes[lvl], null, new Point(p.X, p.Y), r, r);
                    }
                if (Clumps == null) { dc.Pop(); return; }
                for (int i = 0; i < Count && i < Clumps.Length; i++)
                {
                    var c = Clumps[i];
                    // мелкие брызги (от курсора) — тонкие точки без тени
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
