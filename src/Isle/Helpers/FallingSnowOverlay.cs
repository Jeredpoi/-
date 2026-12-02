using System.Collections.Generic;
using System.Windows;
using System.Windows.Media;
using System.Windows.Interop;
using Isle.Native;

namespace Isle.Helpers
{
    /// <summary>Прозрачный click-through слой на высоту экрана для наносов, сорвавшихся с окна.</summary>
    internal sealed class FallingSnowOverlay : Window
    {
        private readonly CapLayer _layer = new();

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
            Content = _layer;
            SourceInitialized += (_, __) =>
            {
                var hwnd = new WindowInteropHelper(this).Handle;
                const int GwlExStyle = -20;
                const int WsExTransparent = 0x20, WsExToolWindow = 0x80, WsExNoActivate = 0x08000000;
                Win32.SetWindowLong(hwnd, GwlExStyle, Win32.GetWindowLong(hwnd, GwlExStyle) | WsExTransparent | WsExToolWindow | WsExNoActivate);
            };
        }

        public void Present(Window source, IReadOnlyList<FallingSnowCap> caps)
        {
            Left = source.Left;
            Top = source.Top;
            Width = source.ActualWidth > 0 ? source.ActualWidth : source.Width;
            Height = SystemParameters.PrimaryScreenHeight;
            _layer.Caps = caps;
            if (!IsVisible) Show();
            _layer.InvalidateVisual();
        }

        private sealed class CapLayer : FrameworkElement
        {
            public IReadOnlyList<FallingSnowCap> Caps;

            public CapLayer() => IsHitTestVisible = false;

            protected override void OnRender(DrawingContext dc)
            {
                if (Caps == null) return;
                foreach (var cap in Caps)
                {
                    if (cap?.Shape == null) continue;
                    dc.PushTransform(new TranslateTransform(0, cap.Offset));
                    dc.DrawGeometry(Brushes.White, null, cap.Shape);
                    dc.Pop();
                }
            }
        }
    }
}
