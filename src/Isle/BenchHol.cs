using System;
using System.IO;
using System.Linq;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Media;
using Isle.Services;

namespace Isle
{
    // стенд: гирлянда (режимы, без верха, гнётся с краем) и раздел «Праздники»
    public static class BenchHol
    {
        private static void Snap(FrameworkElement v, string path, Color bg)
        {
            v.UpdateLayout();
            int W = (int)v.ActualWidth, H = (int)v.ActualHeight;
            var rtb = new System.Windows.Media.Imaging.RenderTargetBitmap(W * 2, H * 2, 192, 192, PixelFormats.Pbgra32);
            var dv = new DrawingVisual();
            using (var dc = dv.RenderOpen()) dc.DrawRectangle(new SolidColorBrush(bg), null, new Rect(0, 0, W, H));
            rtb.Render(dv); rtb.Render(v);
            var enc = new System.Windows.Media.Imaging.PngBitmapEncoder(); enc.Frames.Add(System.Windows.Media.Imaging.BitmapFrame.Create(rtb));
            using var fs = File.Create(path); enc.Save(fs);
        }

        public static async Task RunAsync(MainWindow w, string dir)
        {
            Directory.CreateDirectory(dir);
            var log = new System.Text.StringBuilder();
            var sky = Color.FromRgb(70, 100, 150);
            try
            {
                var s = AppSettings.Current;
                s.WelcomeShown = true; s.AutoUpdateCheck = false; s.ShowInCaptures = true;
                await Task.Delay(3000);
                var root = (FrameworkElement)w.Content;
                foreach (var mode in new[] { "blink", "wave", "music" })
                {
                    MainWindow.BenchFx(true, mode == "music", 120, mode);
                    await Task.Delay(800);
                    for (int i = 0; i < 12; i++) { Snap(root, Path.Combine(dir, $"g-{mode}-{i:00}.png"), sky); await Task.Delay(80); }
                }
                MainWindow.BenchFx(true, true, 120, "music");
                w.Expand("home");
                await Task.Delay(1500);
                for (int i = 0; i < 16; i++) { Snap(root, Path.Combine(dir, $"x-{i:00}.png"), sky); await Task.Delay(80); }
                w.Collapse();
                await Task.Delay(800);
                w.OpenSettings("holidays");
                await Task.Delay(2500);
                var sw = Application.Current.Windows.OfType<Views.SettingsWindow>().FirstOrDefault();
                if (sw != null)
                {
                    Snap((FrameworkElement)sw.Content, Path.Combine(dir, "settings-1.png"), Color.FromRgb(20, 20, 24));
                    var sc = sw.FindName("Scroll") as System.Windows.Controls.ScrollViewer;
                    if (sc != null) { sc.ScrollToVerticalOffset(sc.ScrollableHeight); await Task.Delay(600); Snap((FrameworkElement)sw.Content, Path.Combine(dir, "settings-2.png"), Color.FromRgb(20, 20, 24)); }
                }
                else log.AppendLine("settings window not found");
                log.AppendLine("ok");
            }
            catch (Exception ex) { log.AppendLine("ОШИБКА " + ex); }
            File.WriteAllText(Path.Combine(dir, "hol.txt"), log.ToString());
            Application.Current.Shutdown();
        }
    }
}
