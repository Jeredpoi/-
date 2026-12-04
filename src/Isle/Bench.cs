using System;
using System.IO;
using System.Text;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using Isle.Services;

namespace Isle
{
    public static class Bench
    {
        // кадры острова напрямую (в запись экрана окно острова не попадает): верхняя полоса окна
        private static void Frame(FrameworkElement v, string dir, string name, int height)
        {
            double W = v.ActualWidth;
            const double k = 1.5;
            var rtb = new RenderTargetBitmap((int)(W * k), (int)(height * k), 96 * k, 96 * k, PixelFormats.Pbgra32);
            var dv = new DrawingVisual();
            using (var dc = dv.RenderOpen()) dc.DrawRectangle(new SolidColorBrush(Color.FromRgb(96, 140, 200)), null, new Rect(0, 0, W, height));
            rtb.Render(dv); rtb.Render(v);
            var enc = new PngBitmapEncoder(); enc.Frames.Add(BitmapFrame.Create(rtb));
            using var fs = File.Create(Path.Combine(dir, name + ".png")); enc.Save(fs);
        }

        private static async Task Shoot(MainWindow w, string dir, string prefix, int frames, int height)
        {
            var v = (FrameworkElement)w.Content;
            var t0 = DateTime.UtcNow;
            for (int i = 0; i < frames; i++)
            {
                var due = t0.AddMilliseconds(i * 1000.0 / 30);
                var wait = due - DateTime.UtcNow;
                if (wait > TimeSpan.Zero) await Task.Delay(wait);
                Frame(v, dir, $"{prefix}{i:000}", height);
            }
        }

        public static async Task RunAsync(MainWindow w, string dir)
        {
            Directory.CreateDirectory(Path.Combine(dir, "fx"));
            var log = new StringBuilder();
            try
            {
                AppSettings.Current.WelcomeShown = true;
                AppSettings.Current.AutoUpdateCheck = false;
                AppSettings.Current.WinterSnow = "off";
                await Task.Delay(2000);
                MainWindow.BenchFx(true, false, 120);
                await Task.Delay(1200);
                await Shoot(w, Path.Combine(dir, "fx"), "a", 90, 120);   // гирлянда, свёрнутый
                MainWindow.BenchFx(true, true, 120);
                await Task.Delay(800);
                await Shoot(w, Path.Combine(dir, "fx"), "b", 120, 120);  // гирлянда + край под бит
                MainWindow.BenchFx(false, true, 120);
                await Task.Delay(800);
                await Shoot(w, Path.Combine(dir, "fx"), "c", 90, 120);   // только край под бит
                MainWindow.BenchFx(true, false, 120);
                w.Expand("home");
                await Task.Delay(1500);
                await Shoot(w, Path.Combine(dir, "fx"), "d", 60, 560);   // раскрытый с гирляндой
                log.AppendLine("ok");
            }
            catch (Exception ex) { log.AppendLine("ОШИБКА " + ex); }
            File.WriteAllText(Path.Combine(dir, "fx.txt"), log.ToString(), Encoding.UTF8);
            Application.Current.Shutdown();
        }
    }
}
