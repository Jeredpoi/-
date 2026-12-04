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
    // стенд: плеер на «Главной» и вкладка «Погода»
    public static class BenchPW
    {
        private static void Snap(FrameworkElement v, string path)
        {
            v.UpdateLayout();
            var rtb = new System.Windows.Media.Imaging.RenderTargetBitmap((int)(v.ActualWidth * 2), (int)(v.ActualHeight * 2), 192, 192, PixelFormats.Pbgra32);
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
                var home = new HomeView();
                var win = new Window { Width = 780, Height = 440, WindowStyle = WindowStyle.None, Background = Brushes.Black, Foreground = Brushes.White, Content = new Border { Padding = new Thickness(14), Child = home }, Left = 0, Top = 0, ShowActivated = false };
                win.Show();
                await Task.Delay(1500);
                var m = AppHost.Media.Current;
                m.Title = "No matter what it takes"; m.Artist = "Andrimal"; m.SourceApp = "Spotify"; m.HasSession = true; m.IsPlaying = true;
                m.Duration = TimeSpan.FromSeconds(160); m.Position = TimeSpan.FromSeconds(79); m.PositionStamp = DateTime.Now;
                typeof(HomeView).GetMethod("Refresh", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance)?.Invoke(home, null);
                await Task.Delay(800);
                Snap((FrameworkElement)win.Content, Path.Combine(dir, "home-player.png"));
                win.Close();
                try { await Bench.WeatherShotAsync(dir); } catch (Exception ex) { log.AppendLine("weather: " + ex); }
                log.AppendLine("ok");
            }
            catch (Exception ex) { log.AppendLine("ОШИБКА " + ex); }
            File.WriteAllText(Path.Combine(dir, "pw.txt"), log.ToString());
            Application.Current.Shutdown();
        }
    }
}
