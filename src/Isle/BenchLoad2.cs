using System;
using System.IO;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using Isle.Services;
using Isle.Views;

namespace Isle
{
    // стенд: плавные полоски и цифры нагрузки ПК — серия кадров
    public static class BenchLoad2
    {
        private static void Snap(FrameworkElement v, string path)
        {
            v.UpdateLayout();
            var rtb = new System.Windows.Media.Imaging.RenderTargetBitmap((int)v.ActualWidth, (int)v.ActualHeight, 96, 96, PixelFormats.Pbgra32);
            var dv = new DrawingVisual();
            using (var dc = dv.RenderOpen()) dc.DrawRectangle(Brushes.Black, null, new Rect(0, 0, v.ActualWidth, v.ActualHeight));
            rtb.Render(dv); rtb.Render(v);
            var enc = new System.Windows.Media.Imaging.PngBitmapEncoder(); enc.Frames.Add(System.Windows.Media.Imaging.BitmapFrame.Create(rtb));
            using var fs = File.Create(path); enc.Save(fs);
        }

        public static async Task RunAsync(MainWindow w, string dir)
        {
            Directory.CreateDirectory(dir);
            var log = new System.Text.StringBuilder();
            try
            {
                AppSettings.Current.WelcomeShown = true;
                await Task.Delay(3000);
                var view = new ControlsView();
                var win = new Window { Width = 780, Height = 440, WindowStyle = WindowStyle.None, Background = Brushes.Black, Foreground = Brushes.White, Content = new Border { Padding = new Thickness(14), Child = view }, Left = 0, Top = 0, ShowActivated = false };
                win.Show();
                view.OnShown();
                await Task.Delay(1200);
                var fe = (FrameworkElement)win.Content;
                var seq = new (int c, int r, int g, double d, double u)[] { (12, 41, 5, 120e3, 20e3), (87, 63, 54, 8.4e6, 1.2e6), (23, 48, 91, 350e3, 60e3) };
                int k = 0;
                view.SetLoad(seq[0].c, seq[0].r, seq[0].g, seq[0].d, seq[0].u);
                await Task.Delay(1500);
                for (int i = 1; i < seq.Length; i++)
                {
                    view.SetLoad(seq[i].c, seq[i].r, seq[i].g, seq[i].d, seq[i].u);
                    for (int f = 0; f < 22; f++) { Snap(fe, Path.Combine(dir, $"m{k++:000}.png")); await Task.Delay(50); }
                }
                win.Close();
                log.AppendLine("ok");
            }
            catch (Exception ex) { log.AppendLine("ОШИБКА " + ex); }
            File.WriteAllText(Path.Combine(dir, "load.txt"), log.ToString());
            Application.Current.Shutdown();
        }
    }
}
