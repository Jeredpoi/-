using System;
using System.Collections;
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
    public static class BenchSnow
    {
        [DllImport("user32.dll")] private static extern bool SetCursorPos(int x, int y);
        private static StreamWriter _phases;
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
        private static void Phase(string name) { _phases.WriteLine(DateTime.UtcNow.ToString("O") + "\t" + name); _phases.Flush(); }

        private static void Fill(object snow, IntPtr hwnd, StringBuilder log)
        {
            var list = (IList)typeof(Isle.Helpers.SnowFall).GetField("_ledges", BindingFlags.NonPublic | BindingFlags.Instance).GetValue(snow);
            foreach (var l in list)
            {
                var t = l.GetType();
                if ((IntPtr)t.GetField("Hwnd").GetValue(l) != hwnd) continue;
                var d = (double[])t.GetField("Depths").GetValue(l);
                var r = new Random(3);
                for (int i = 0; i < d.Length; i++) d[i] = 4 + r.NextDouble() * 3;
                t.GetField("Dirty").SetValue(l, true);
                log.AppendLine("filled cells=" + d.Length);
                return;
            }
            log.AppendLine("ledge not found; ledges=" + list.Count);
        }

        public static async Task RunAsync(MainWindow w, string dir)
        {
            Directory.CreateDirectory(dir);
            var log = new StringBuilder();
            _phases = new StreamWriter(Path.Combine(dir, "bench-phases.txt"));
            try
            {
                AppSettings.Current.WelcomeShown = true;
                AppSettings.Current.AutoUpdateCheck = false;
                AppSettings.Current.WinterSnow = "on";
                AppSettings.Current.WindowSnowPiles = true;
                AppSettings.Current.ShowInCaptures = true;
                typeof(MainWindow).GetMethod("ApplyAppearance")?.Invoke(w, null);
                await Task.Delay(1200);
                double cx = SystemParameters.PrimaryScreenWidth / 2;
                var test = new Window { Title = "Снег тест", Width = 520, Height = 320, Left = cx - 260, Top = 230, Background = Brushes.White, ShowActivated = false, WindowStartupLocation = WindowStartupLocation.Manual };
                test.Show();
                var hwnd = new System.Windows.Interop.WindowInteropHelper(test).Handle;
                await Task.Delay(1300);
                Fill(w.Snow, hwnd, log);
                Phase("filled");
                await Task.Delay(300);
                Snap(w.Snow, dir, "pile-1-filled");
                await Task.Delay(900);
                Phase("slowmove");
                for (int i = 0; i < 30; i++) { test.Left += 4; await Task.Delay(33); if (i == 15) Snap(w.Snow, dir, "pile-2-moving"); }
                Phase("slowmove-end");
                await Task.Delay(700);
                Phase("jerk");
                for (int i = 0; i < 6; i++) { test.Left -= 50; await Task.Delay(16); }
                Phase("jerk-end");
                await Task.Delay(100);
                Snap(w.Snow, dir, "pile-3-after-jerk");
                await Task.Delay(1600);
                Fill(w.Snow, hwnd, log);
                Phase("refill");
                await Task.Delay(300);
                Snap(w.Snow, dir, "pile-4-refill");
                await Task.Delay(600);
                Phase("blow");
                // курсор: экранные пиксели; масштаб берём из PresentationSource
                var src = PresentationSource.FromVisual(w);
                double k = src?.CompositionTarget?.TransformToDevice.M11 ?? 1;
                int y = (int)((test.Top - 3) * k);
                for (int i = 0; i <= 30; i++) { SetCursorPos((int)((test.Left + 20 + i * 15) * k), y); await Task.Delay(20); }
                Snap(w.Snow, dir, "pile-5-blown");
                SetCursorPos(10, 900);
                Phase("blow-end");
                await Task.Delay(1500);
                Phase("close");
                test.Close();
                await Task.Delay(2000);
                Phase("end");
                log.AppendLine("ok");
            }
            catch (Exception ex) { log.AppendLine("ОШИБКА " + ex); }
            _phases.Dispose();
            File.WriteAllText(Path.Combine(dir, "snow.txt"), log.ToString(), Encoding.UTF8);
            Application.Current.Shutdown();
        }
    }
}
