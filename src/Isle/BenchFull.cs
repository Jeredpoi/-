using System;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Media;
using Isle.Services;

namespace Isle
{
    // стенд: снег по всему экрану, 200 %
    public static class BenchFull
    {
        [DllImport("user32.dll")] private static extern bool SetCursorPos(int x, int y);
        [DllImport("user32.dll")] private static extern IntPtr FindWindow(string c, string t);

        public static async Task RunAsync(MainWindow w, string dir)
        {
            Directory.CreateDirectory(dir);
            var log = new System.Text.StringBuilder();
            void L(string s) => log.AppendLine(DateTime.UtcNow.ToString("HH:mm:ss.fff") + " " + s);
            Process proc = null;
            var frames = new System.Collections.Generic.List<double>();
            var sw = Stopwatch.StartNew(); double last = 0;
            EventHandler onFrame = (_, __) => { double t = sw.Elapsed.TotalMilliseconds; frames.Add(t - last); last = t; };
            try
            {
                var s = AppSettings.Current;
                s.WelcomeShown = true; s.AutoUpdateCheck = false; s.ShowInCaptures = true;
                s.WinterSnow = "on"; s.WindowSnowPiles = true; s.SnowFullScreen = true; s.SnowAmount = 200;
                typeof(MainWindow).GetMethod("ApplyAppearance")?.Invoke(w, null);
                w.RefreshSnow();
                await Task.Delay(1000);
                var src = PresentationSource.FromVisual(w);
                double k = src?.CompositionTarget?.TransformToDevice.M11 ?? 1;
                int px = (int)(260 * k), py = (int)(330 * k), pw = (int)(500 * k), ph = (int)(300 * k);
                string ps = "Add-Type -AssemblyName System.Windows.Forms; $f=New-Object System.Windows.Forms.Form; $f.Text='SnowTest'; " +
                            $"$f.StartPosition='Manual'; $f.Left={px}; $f.Top={py}; $f.Width={pw}; $f.Height={ph}; $f.BackColor='White'; $f.TopMost=$true; [void]$f.ShowDialog()";
                proc = Process.Start(new ProcessStartInfo("powershell.exe", "-NoProfile -WindowStyle Hidden -Command \"" + ps + "\"") { UseShellExecute = false, CreateNoWindow = true });
                SetCursorPos(5, (int)(600 * k));
                await Task.Delay(8000);
                last = sw.Elapsed.TotalMilliseconds; CompositionTarget.Rendering += onFrame;
                await Task.Delay(3000);
                CompositionTarget.Rendering -= onFrame;
                frames.Sort(); if (frames.Count > 0) L($"frames n={frames.Count} median={frames[frames.Count / 2]:F1}ms p95={frames[(int)(frames.Count * .95)]:F1}ms");
                await Task.Delay(14000);
                L($"amount={w.Snow.Amount} full={w.Snow.FullScreen}");
                L("ok");
            }
            catch (Exception ex) { L("ОШИБКА " + ex); }
            try { proc?.Kill(); } catch { }
            File.WriteAllText(Path.Combine(dir, "full.txt"), log.ToString());
            Application.Current.Shutdown();
        }
    }
}
