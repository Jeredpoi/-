using System;
using System.Runtime.InteropServices;
using System.Windows.Interop;
using System.Windows.Media;
using Isle.Native;
using Isle.Services;

namespace Isle.Helpers
{
    /// <summary>
    /// Общий приём «прозрачное окно без layered-битмапа»: вместо AllowsTransparency (система копирует весь битмап окна каждый кадр)
    /// окно остаётся обычным, а прозрачность даёт DWM: WS_EX_LAYERED + альфа 255 + расширение рамки на всё окно + прозрачный фон отрисовки.
    /// Пробник решает до создания окна; если он не прошёл — окно остаётся на старом пути (AllowsTransparency).
    /// </summary>
    internal static class GpuWindow
    {
        [StructLayout(LayoutKind.Sequential)]
        private struct Margins { public int Left, Right, Top, Bottom; }
        [DllImport("user32.dll")] private static extern bool SetLayeredWindowAttributes(IntPtr hwnd, uint crKey, byte bAlpha, uint dwFlags);
        [DllImport("dwmapi.dll")] private static extern int DwmExtendFrameIntoClientArea(IntPtr hwnd, ref Margins m);
        [DllImport("dwmapi.dll")] private static extern int DwmIsCompositionEnabled(out bool enabled);
        [StructLayout(LayoutKind.Sequential)]
        private struct BlurBehind { public int Flags; public bool Enable; public IntPtr Region; public bool TransitionOnMaximized; }
        [DllImport("dwmapi.dll")] private static extern int DwmEnableBlurBehindWindow(IntPtr hwnd, ref BlurBehind b);
        [DllImport("gdi32.dll")] private static extern IntPtr CreateRectRgn(int l, int t, int r, int b);
        [DllImport("gdi32.dll")] private static extern bool DeleteObject(IntPtr o);

        public const int WsExLayered = 0x80000, WsExTransparent = 0x20;

        /// <summary>Решение до показа окна: DWM включён и расширение рамки на пробном окне проходит.</summary>
        public static bool Probe(out string why)
        {
            why = "";
            HwndSource probe = null;
            try
            {
                if (DwmIsCompositionEnabled(out bool on) != 0 || !on) { why = "DWM-композиция выключена"; return false; }
                probe = new HwndSource(new HwndSourceParameters("IsleGpuProbe") { Width = 1, Height = 1, WindowStyle = unchecked((int)0x80000000) /* WS_POPUP */ });
                var m = new Margins { Left = -1, Right = -1, Top = -1, Bottom = -1 };
                int hr = DwmExtendFrameIntoClientArea(probe.Handle, ref m);
                if (hr != 0) { why = "DwmExtendFrame hr=0x" + hr.ToString("X"); return false; }
                return true;
            }
            catch (Exception e) { why = e.GetType().Name; return false; }
            finally { try { probe?.Dispose(); } catch { } }
        }

        /// <summary>Настроить уже созданное окно (из SourceInitialized): layered + альфа 255 + «размытие позади» с пустой областью + прозрачный фон.</summary>
        public static bool Apply(IntPtr hwnd, string tag)
        {
            try
            {
                int ex = Win32.GetWindowLong(hwnd, Win32.GWL_EXSTYLE);
                Win32.SetWindowLong(hwnd, Win32.GWL_EXSTYLE, ex | WsExLayered);
                SetLayeredWindowAttributes(hwnd, 0, 255, 0x2 /* LWA_ALPHA */);
                // Альфу окна DWM учитывает через «размытие позади» с пустой областью (размытия нет, подложки нет).
                // Растянутая на всё окно рамка давала серо-красную подложку цвета заголовка (Windows 11) — она только запасной путь.
                var rgn = CreateRectRgn(0, 0, -1, -1);
                var bb = new BlurBehind { Flags = 0x1 | 0x2 /* ENABLE | BLURREGION */, Enable = true, Region = rgn };
                int hr = DwmEnableBlurBehindWindow(hwnd, ref bb);
                if (rgn != IntPtr.Zero) DeleteObject(rgn);
                if (hr != 0)
                {
                    Journal.Debug(tag, "blur-behind hr=0x" + hr.ToString("X") + ", запасной путь — DWM-рамка");
                    var m = new Margins { Left = -1, Right = -1, Top = -1, Bottom = -1 };
                    if (DwmExtendFrameIntoClientArea(hwnd, ref m) != 0) throw new InvalidOperationException("DwmExtendFrame");
                }
                var src = HwndSource.FromHwnd(hwnd);
                if (src?.CompositionTarget != null) src.CompositionTarget.BackgroundColor = Colors.Transparent;
                return true;
            }
            catch (Exception e) { Journal.Debug(tag, "GPU-настройка окна не удалась: " + e.GetType().Name); return false; }
        }
    }
}
