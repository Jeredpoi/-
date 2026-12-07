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
    /// <summary>
    /// Своя оконная процедура поверх WPF, которая не даёт снять нужные биты расширенного стиля (прежде всего WS_EX_LAYERED).
    /// WPF у окна без AllowsTransparency вычищает layered в своём обработчике WM_STYLECHANGING — без него окно на GPU-пути
    /// получает серый фон и перестаёт пропускать клики. Обработчик WPF вызывается первым, мы правим STYLESTRUCT последними,
    /// поэтому смены стиля просто не происходит (без повторных SetWindowLong — от такой «войны» раньше зависал остров).
    /// При WM_NCDESTROY возвращаем процедуру WPF.
    /// </summary>
    internal sealed class StyleGuard
    {
        private delegate IntPtr WndProcFn(IntPtr hwnd, int msg, IntPtr wParam, IntPtr lParam);
        [DllImport("user32.dll", EntryPoint = "SetWindowLongPtrW")] private static extern IntPtr SetWndProc(IntPtr hwnd, int index, WndProcFn proc);
        [DllImport("user32.dll", EntryPoint = "SetWindowLongPtrW")] private static extern IntPtr SetWndProcPtr(IntPtr hwnd, int index, IntPtr proc);
        [DllImport("user32.dll", EntryPoint = "CallWindowProcW")] private static extern IntPtr CallWindowProc(IntPtr prev, IntPtr hwnd, int msg, IntPtr wParam, IntPtr lParam);
        [StructLayout(LayoutKind.Sequential)] private struct StyleStruct { public int Old, New; }

        private readonly WndProcFn _proc;   // держим ссылку, чтобы делегат не собрал сборщик мусора
        private IntPtr _prev;
        private readonly int _keep;
        private readonly string _tag;
        private int _logged;
        /// <summary>false — пока окно настраивается: биты ещё не выставлены, не вмешиваемся.</summary>
        public bool Armed { get; set; }

        private StyleGuard(int keep, string tag) { _keep = keep; _tag = tag; _proc = Proc; }

        public static StyleGuard Attach(IntPtr hwnd, int keepBits, string tag)
        {
            if (hwnd == IntPtr.Zero) return null;
            var g = new StyleGuard(keepBits, tag);
            g._prev = SetWndProc(hwnd, -4 /* GWLP_WNDPROC */, g._proc);
            if (g._prev == IntPtr.Zero) { Journal.Debug(tag, "не удалось подменить оконную процедуру"); return null; }
            return g;
        }

        private IntPtr Proc(IntPtr hwnd, int msg, IntPtr wParam, IntPtr lParam)
        {
            const int WmStyleChanging = 0x007C, GwlExStyle = -20, WmNcDestroy = 0x0082;
            var prev = _prev;
            if (msg == WmNcDestroy) { SetWndProcPtr(hwnd, -4, prev); _prev = IntPtr.Zero; }
            var r = CallWindowProc(prev, hwnd, msg, wParam, lParam);
            if (msg == WmStyleChanging && Armed && wParam.ToInt32() == GwlExStyle)
            {
                var ss = Marshal.PtrToStructure<StyleStruct>(lParam);
                if ((ss.New & _keep) != _keep)
                {
                    ss.New |= _keep;
                    Marshal.StructureToPtr(ss, lParam, false);
                    if (_logged++ < 3) Journal.Debug(_tag, "попытка снять стиль окна отклонена");
                }
            }
            return r;
        }
    }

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
