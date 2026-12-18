using System;
using System.Collections.Generic;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;

namespace Isle.Services
{
    /// <summary>
    /// Поиск окна приложения, приславшего уведомление, и вывод его на передний план.
    /// Ищем по AUMID окна (Store-приложения, PWA, Telegram и т. п. — у них AUMID задан у самого окна)
    /// и по exe (окна обычных программ, в том числе у браузеров, где главный процесс без окна).
    /// Окно свёрнуто — разворачиваем, на другом рабочем столе — переключаемся.
    /// </summary>
    internal static class NotificationWindows
    {
        private delegate bool EnumProc(IntPtr hwnd, IntPtr lParam);
        [DllImport("user32.dll")] private static extern bool EnumWindows(EnumProc cb, IntPtr lParam);
        [DllImport("user32.dll")] private static extern bool IsWindowVisible(IntPtr h);
        [DllImport("user32.dll")] private static extern bool IsIconic(IntPtr h);
        [DllImport("user32.dll")] private static extern bool ShowWindow(IntPtr h, int cmd);
        [DllImport("user32.dll")] private static extern IntPtr GetWindow(IntPtr h, uint cmd);
        [DllImport("user32.dll")] private static extern int GetWindowLong(IntPtr h, int index);
        [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
        [DllImport("user32.dll")] private static extern bool AllowSetForegroundWindow(int pid);
        [DllImport("user32.dll")] private static extern IntPtr GetForegroundWindow();
        [DllImport("dwmapi.dll")] private static extern int DwmGetWindowAttribute(IntPtr h, int attr, out int value, int size);
        [DllImport("kernel32.dll")] private static extern IntPtr OpenProcess(uint access, bool inherit, uint pid);
        [DllImport("kernel32.dll")] private static extern bool CloseHandle(IntPtr h);
        [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] private static extern bool QueryFullProcessImageName(IntPtr h, uint flags, StringBuilder sb, ref int size);
        [DllImport("shell32.dll")] private static extern int SHGetPropertyStoreForWindow(IntPtr h, ref Guid riid, [MarshalAs(UnmanagedType.Interface)] out object store);
        [DllImport("ole32.dll")] private static extern int PropVariantClear(ref PropVariant pv);

        [StructLayout(LayoutKind.Sequential)] private struct PropKey { public Guid fmtid; public uint pid; }
        [StructLayout(LayoutKind.Sequential)] private struct PropVariant { public ushort vt, r1, r2, r3; public IntPtr p, p2; }

        [ComImport, Guid("886D8EEB-8CF2-4446-8D02-CDBA1DBDCF99"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
        private interface IPropertyStore
        {
            [PreserveSig] int GetCount(out uint count);
            [PreserveSig] int GetAt(uint index, out PropKey key);
            [PreserveSig] int GetValue(ref PropKey key, out PropVariant value);
        }

        private const int GWL_EXSTYLE = -20, WS_EX_TOOLWINDOW = 0x80, WS_EX_NOACTIVATE = 0x08000000;
        private static readonly PropKey AppIdKey = new() { fmtid = new Guid("9F4C2855-9F79-4B39-A8D0-E1D42DE1D5F3"), pid = 5 };

        /// <summary>Разрешить запускаемому приложению занять передний план (иначе его окно мигает в панели задач).</summary>
        public static void AllowAnyForeground() { try { AllowSetForegroundWindow(-1); } catch { } }

        private static bool IsCandidate(IntPtr h, uint myPid)
        {
            if (!IsWindowVisible(h) || GetWindow(h, 4) != IntPtr.Zero) return false; // невидимое или с владельцем (диалог)
            int ex = GetWindowLong(h, GWL_EXSTYLE);
            if ((ex & WS_EX_TOOLWINDOW) != 0 || (ex & WS_EX_NOACTIVATE) != 0) return false; // всплывашки, наложения
            GetWindowThreadProcessId(h, out var pid);
            return pid != myPid;
        }

        private static bool Cloaked(IntPtr h) => DwmGetWindowAttribute(h, 14, out int v, 4) == 0 && v != 0;

        private static string WindowAumid(IntPtr h)
        {
            object o = null;
            try
            {
                var iid = new Guid("886D8EEB-8CF2-4446-8D02-CDBA1DBDCF99");
                if (SHGetPropertyStoreForWindow(h, ref iid, out o) != 0 || o is not IPropertyStore store) return null;
                var key = AppIdKey;
                if (store.GetValue(ref key, out var pv) != 0) return null;
                try { return pv.vt == 31 && pv.p != IntPtr.Zero ? Marshal.PtrToStringUni(pv.p) : null; }
                finally { PropVariantClear(ref pv); }
            }
            catch { return null; }
            finally { if (o != null && Marshal.IsComObject(o)) Marshal.ReleaseComObject(o); }
        }

        private static string ExeOf(IntPtr h)
        {
            GetWindowThreadProcessId(h, out var pid);
            var proc = OpenProcess(0x1000, false, pid); // PROCESS_QUERY_LIMITED_INFORMATION
            if (proc == IntPtr.Zero) return null;
            try
            {
                var sb = new StringBuilder(520);
                int n = sb.Capacity;
                return QueryFullProcessImageName(proc, 0, sb, ref n) ? sb.ToString(0, n) : null;
            }
            finally { CloseHandle(proc); }
        }

        /// <summary>Перебор окон верхнего уровня; match решает, подходит ли окно. Возвращает лучшее: не «скрытое» (cloaked) важнее.</summary>
        private static IntPtr Find(Func<IntPtr, bool> match, out bool onlyCloaked)
        {
            uint me = (uint)Environment.ProcessId;
            IntPtr best = IntPtr.Zero, cloaked = IntPtr.Zero;
            EnumWindows((h, _) =>
            {
                try
                {
                    if (!IsCandidate(h, me) || !match(h)) return true;
                    if (Cloaked(h)) { if (cloaked == IntPtr.Zero) cloaked = h; return true; }
                    best = h;
                    return false;
                }
                catch { return true; }
            }, IntPtr.Zero);
            onlyCloaked = best == IntPtr.Zero && cloaked != IntPtr.Zero;
            return best != IntPtr.Zero ? best : cloaked;
        }

        private static bool Show(IntPtr h)
        {
            // вывод вперёд — из потока интерфейса: у фонового потока нет очереди ввода, и AttachThreadInput с ним не срабатывает
            var d = System.Windows.Application.Current?.Dispatcher;
            if (d != null && !d.CheckAccess()) { try { return d.Invoke(() => Show(h)); } catch { } }
            if (IsIconic(h)) ShowWindow(h, 9); // SW_RESTORE — только если свёрнуто (развёрнутое не уменьшаем)
            Isle.Native.Win32.ForceForeground(h);
            return true;
        }

        /// <summary>Окно, у которого AUMID совпадает с AUMID уведомления. Store-приложение, у которого окно «спит» (cloaked), не трогаем — его будит активация.</summary>
        public static bool FocusByAumid(string aumid)
        {
            if (string.IsNullOrWhiteSpace(aumid)) return false;
            var h = Find(w => string.Equals(WindowAumid(w), aumid, StringComparison.OrdinalIgnoreCase), out bool onlyCloaked);
            if (h == IntPtr.Zero || (onlyCloaked && aumid.Contains('!'))) return false;
            Journal.Debug("notify", "окно найдено по AUMID");
            return Show(h);
        }

        /// <summary>Окно любого процесса из этого exe (у браузеров и Electron главный процесс часто без окна).</summary>
        public static bool FocusByExe(string exe)
        {
            if (string.IsNullOrWhiteSpace(exe)) return false;
            var h = Find(w => string.Equals(ExeOf(w), exe, StringComparison.OrdinalIgnoreCase), out _);
            if (h == IntPtr.Zero) return false;
            Journal.Debug("notify", "окно найдено по exe");
            return Show(h);
        }

        /// <summary>Окно процесса с таким именем exe («claude.exe») из любой папки: у Squirrel/Electron ярлык ведёт на заглушку,
        /// а окно у exe в подпапке версии.</summary>
        public static bool FocusByExeName(string exeName)
        {
            if (string.IsNullOrWhiteSpace(exeName)) return false;
            var h = Find(w => string.Equals(Path.GetFileName(ExeOf(w) ?? ""), exeName, StringComparison.OrdinalIgnoreCase), out _);
            if (h == IntPtr.Zero) return false;
            Journal.Debug("notify", "окно найдено по имени exe");
            return Show(h);
        }

        /// <summary>Имя exe процесса, чьё окно сейчас впереди. null — не узнать.</summary>
        public static string ForegroundExeName()
        {
            try { var fg = GetForegroundWindow(); return fg == IntPtr.Zero ? null : Path.GetFileName(ExeOf(fg) ?? ""); }
            catch { return null; }
        }
    }
}
