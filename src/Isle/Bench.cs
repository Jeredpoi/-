using System;
using System.IO;
using System.Text;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Media;
using Isle.Services;

namespace Isle
{
    public static class Bench
    {
        private static void SnapEl(FrameworkElement v, string dir, string name)
        {
            v.UpdateLayout();
            const double k = 2;
            double W = v.ActualWidth, H = v.ActualHeight;
            var rtb = new System.Windows.Media.Imaging.RenderTargetBitmap((int)(W * k), (int)(H * k), 96 * k, 96 * k, PixelFormats.Pbgra32);
            var dv = new DrawingVisual();
            using (var dc = dv.RenderOpen()) dc.DrawRectangle(new SolidColorBrush(Color.FromRgb(150, 160, 175)), null, new Rect(0, 0, W, H));
            rtb.Render(dv);
            rtb.Render(v);
            var enc = new System.Windows.Media.Imaging.PngBitmapEncoder(); enc.Frames.Add(System.Windows.Media.Imaging.BitmapFrame.Create(rtb));
            using var fs = File.Create(Path.Combine(dir, name + ".png")); enc.Save(fs);
        }

        public static async Task RunAsync(MainWindow w, string dir)
        {
            Directory.CreateDirectory(dir);
            var log = new StringBuilder();
            try
            {
                AppSettings.Current.WelcomeShown = true;
                AppSettings.Current.AutoUpdateCheck = false;
                await Task.Delay(2500);
                Isle.Services.DeviceBattery.ShowSample(kind: "mouse", percent: 15);
                await Task.Delay(1500);
                SnapEl((FrameworkElement)w.Content, dir, "battery-mouse");
                await Task.Delay(6000);
                Isle.Services.DeviceBattery.ShowSample(kind: "headphones", percent: 5, name: "WH-1000XM4");
                await Task.Delay(1500);
                SnapEl((FrameworkElement)w.Content, dir, "battery-headphones");
                log.AppendLine("ok");
            }
            catch (Exception ex) { log.AppendLine("ОШИБКА " + ex); }
            File.WriteAllText(Path.Combine(dir, "notif.txt"), log.ToString(), Encoding.UTF8);
            Application.Current.Shutdown();
        }
    }
}
