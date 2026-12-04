using System;
using System.Collections;
using System.Diagnostics;
using System.IO;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Media;
using Isle.Services;

namespace Isle
{
    public static class BenchSnow2
    {
        [DllImport("user32.dll")] private static extern bool SetCursorPos(int x, int y);
        [DllImport("user32.dll")] private static extern IntPtr FindWindow(string c, string t);
        [StructLayout(LayoutKind.Sequential)] private struct RECT { public int L, T, R, B; }
        [DllImport("user32.dll")] private static extern bool GetWindowRect(IntPtr h, out RECT r);
        [StructLayout(LayoutKind.Sequential)] private struct APPBARDATA { public int cbSize; public IntPtr hWnd; public uint msg; public uint edge; public RECT rc; public IntPtr lParam; }
        [DllImport("shell32.dll")] private static extern IntPtr SHAppBarMessage(uint msg, ref APPBARDATA d);

        private static readonly BindingFlags F = BindingFlags.NonPublic | BindingFlags.Instance;
        private static StringBuilder _log = new();
        private static void L(string s) { _log.AppendLine(DateTime.UtcNow.ToString("HH:mm:ss.fff") + " " + s); }

        private static void Snap(FrameworkElement v, string dir, string name)
        {
            v.UpdateLayout();
            double W = v.ActualWidth, H = v.ActualHeight;
            var rtb = new System.Windows.Media.Imaging.RenderTargetBitmap((int)W, (int)H, 96, 96, PixelFormats.Pbgra32);
            var dv = new DrawingVisual();
            using (var dc = dv.RenderOpen()) dc.DrawRectangle(new SolidColorBrush(Color.FromRgb(70, 90, 120)), null, new Rect(0, 0, W, H));
            rtb.Render(dv); rtb.Render(v);
            var enc = new System.Windows.Media.Imaging.PngBitmapEncoder(); enc.Frames.Add(System.Windows.Media.Imaging.BitmapFrame.Create(rtb));
            using var fs = File.Create(Path.Combine(dir, name + ".png")); enc.Save(fs);
        }

        private static void Stats(object snow, IntPtr hwnd, string tag)
        {
            var list = (IList)typeof(Isle.Helpers.SnowFall).GetField("_ledges", F).GetValue(snow);
            bool found = false;
            foreach (var l in list)
            {
                var t = l.GetType();
                if ((IntPtr)t.GetField("Hwnd").GetValue(l) != hwnd) continue;
                found = true;
                var d = (double[])t.GetField("Depths").GetValue(l);
                var v = (bool[])t.GetField("Visible").GetValue(l);
                double sum = 0, max = 0; int vis = 0;
                for (int i = 0; i < d.Length; i++) { sum += d[i]; max = Math.Max(max, d[i]); if (v[i]) vis++; }
                L($"{tag}: cells={d.Length} visible={vis} avg={sum / d.Length:F2} max={max:F2}");
            }
            if (!found) L($"{tag}: ledge not found, ledges={list.Count}");
            var floor = typeof(Isle.Helpers.SnowFall).GetField("_floor", F).GetValue(snow);
            double ft = (double)typeof(Isle.Helpers.SnowFall).GetField("_floorTop", F).GetValue(snow);
            int nc = (int)typeof(Isle.Helpers.SnowFall).GetField("_nc", F).GetValue(snow);
            double fs = 0;
            if (floor != null) foreach (var x in (double[])floor.GetType().GetField("Depths").GetValue(floor)) fs += x;
            var ov = typeof(Isle.Helpers.SnowFall).GetField("_overlay", F).GetValue(snow) as Window;
            var tray = FindWindow("Shell_TrayWnd", null); GetWindowRect(tray, out var tr);
            L($"   floorTop={ft:F1} floorSum={fs:F1} clumps={nc} overlay={(ov == null ? "none" : $"top={ov.Top:F0} h={ov.Height:F0}")} trayTop={tr.T}");
        }

        public static async Task RunAsync(MainWindow w, string dir)
        {
            Directory.CreateDirectory(dir);
            var frames = new System.Collections.Generic.List<double>();
            var sw = Stopwatch.StartNew(); double last = 0; bool rec = false;
            EventHandler onFrame = (_, __) => { double t = sw.Elapsed.TotalMilliseconds; if (rec) frames.Add(t - last); last = t; };
            try
            {
                AppSettings.Current.WelcomeShown = true;
                AppSettings.Current.AutoUpdateCheck = false;
                AppSettings.Current.WinterSnow = "on";
                AppSettings.Current.WindowSnowPiles = true;
                AppSettings.Current.ShowInCaptures = true;
                typeof(MainWindow).GetMethod("ApplyAppearance")?.Invoke(w, null);
                // панель задач с автоскрытием, как у пользователя
                var ab = new APPBARDATA { cbSize = Marshal.SizeOf<APPBARDATA>(), lParam = (IntPtr)1 };
                SHAppBarMessage(0x0000000A /* ABM_SETSTATE */, ref ab);
                await Task.Delay(1500);
                var src = PresentationSource.FromVisual(w);
                double k = src?.CompositionTarget?.TransformToDevice.M11 ?? 1;
                double cx = SystemParameters.PrimaryScreenWidth / 2;
                // окно чужого процесса: окна самого Isle сугробы теперь пропускают
                var test = new { Left = cx - 260, Top = 230.0 };
                int px = (int)(test.Left * k), py = (int)(test.Top * k), pw = (int)(520 * k), ph = (int)(320 * k);
                string ps = "Add-Type -AssemblyName System.Windows.Forms; $f=New-Object System.Windows.Forms.Form; $f.Text='SnowTest'; " +
                            $"$f.StartPosition='Manual'; $f.Left={px}; $f.Top={py}; $f.Width={pw}; $f.Height={ph}; $f.BackColor='White'; $f.TopMost=$true; [void]$f.ShowDialog()";
                var proc = Process.Start(new ProcessStartInfo("powershell.exe", "-NoProfile -WindowStyle Hidden -Command \"" + ps + "\"") { UseShellExecute = false, CreateNoWindow = true });
                IntPtr hwnd = IntPtr.Zero;
                for (int i = 0; i < 100 && hwnd == IntPtr.Zero; i++) { await Task.Delay(100); hwnd = FindWindow(null, "SnowTest"); }
                L($"test hwnd={hwnd}");
                for (int s = 2; s <= 12; s += 2) { await Task.Delay(2000); Stats(w.Snow, hwnd, $"accum {s}s"); }
                Snap(w.Snow, dir, "a-accum-12s");
                // кадры в покое (для сравнения со сдуванием)
                CompositionTarget.Rendering += onFrame; rec = true; await Task.Delay(1500); rec = false; CompositionTarget.Rendering -= onFrame;
                frames.Sort(); if (frames.Count > 0) L($"idle frames n={frames.Count} median={frames[frames.Count / 2]:F1}ms p95={frames[(int)(frames.Count * .95)]:F1}ms"); frames.Clear();
                last = sw.Elapsed.TotalMilliseconds;

                // взмах курсором — заводит слой комьев (раньше он «закрывал» окна и сугроб пропадал)
                last = sw.Elapsed.TotalMilliseconds; CompositionTarget.Rendering += onFrame; rec = true;
                int y = (int)((test.Top - 4) * k);
                for (int rep = 0; rep < 2; rep++)
                    for (int i = 0; i <= 34; i++) { SetCursorPos((int)((test.Left + 10 + (rep == 0 ? i : 34 - i) * 15) * k), y); await Task.Delay(16); }
                rec = false;
                Stats(w.Snow, hwnd, "after blow");
                Snap(w.Snow, dir, "b-blown");
                SetCursorPos(30, (int)(500 * k));
                for (int s = 2; s <= 8; s += 2) { await Task.Delay(2000); Stats(w.Snow, hwnd, $"regrow {s}s"); }
                Snap(w.Snow, dir, "c-regrow");

                // закрываем — снег падает на панель задач
                try { proc.Kill(); } catch { }
                await Task.Delay(3500);
                Stats(w.Snow, IntPtr.Zero, "after close (floor)");
                // курсор вниз — панель выезжает, намёт должен подняться с ней
                int sh = (int)(SystemParameters.PrimaryScreenHeight * k);
                SetCursorPos((int)(cx * k), sh - 1);
                await Task.Delay(1500);
                Stats(w.Snow, IntPtr.Zero, "taskbar shown");
                var tray = FindWindow("Shell_TrayWnd", null); GetWindowRect(tray, out var tr);
                // метём по верхней кромке панели
                for (int rep = 0; rep < 3; rep++)
                    for (int i = 0; i <= 60; i++) { SetCursorPos((int)((cx - 450 + (rep % 2 == 0 ? i : 60 - i) * 15) * k), tr.T + 2); await Task.Delay(16); }
                await Task.Delay(400);
                Stats(w.Snow, IntPtr.Zero, "after floor sweep");
                SetCursorPos((int)(cx * k), (int)(400 * k));
                await Task.Delay(1500);
                Stats(w.Snow, IntPtr.Zero, "taskbar hidden");
                frames.Sort();
                if (frames.Count > 0) L($"blow frames n={frames.Count} median={frames[frames.Count / 2]:F1}ms p95={frames[(int)(frames.Count * .95)]:F1}ms max={frames[^1]:F1}ms");
                L("ok");
            }
            catch (Exception ex) { L("ОШИБКА " + ex); }
            CompositionTarget.Rendering -= onFrame;
            File.WriteAllText(Path.Combine(dir, "snow.txt"), _log.ToString(), Encoding.UTF8);
            Application.Current.Shutdown();
        }
    }
}
