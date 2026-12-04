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
        public void Present(Window source, SnowClump[] clumps, int count, double screenBottom)
        {
            double w = source.ActualWidth > 0 ? source.ActualWidth : source.Width;
            double h = Math.Max(100, screenBottom);
            if (Left != source.Left) Left = source.Left;
            if (Top != source.Top) Top = source.Top;
            if (Math.Abs(Width - w) > 0.5) Width = w;
            if (Math.Abs(Height - h) > 0.5) Height = h;
            _layer.Clumps = clumps;
            _layer.Count = count;
            if (!IsVisible) Show();
            _layer.InvalidateVisual();
        }

        private sealed class ClumpLayer : FrameworkElement
        {
            public SnowClump[] Clumps;
            public int Count;
            private static readonly Brush Snow = MakeSnow(), Shadow = MakeShadow();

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
                if (Clumps == null) return;
                for (int i = 0; i < Count && i < Clumps.Length; i++)
                {
                    var c = Clumps[i];
                    // мягкая тень под комом — его видно и на белом окне
                    dc.DrawEllipse(Shadow, null, new Point(c.X, c.Y + .7), c.R + 1.1, c.R + 1.1);
                    dc.DrawEllipse(Snow, null, new Point(c.X, c.Y), c.R, c.R);
                }
            }
        }
    }
}
