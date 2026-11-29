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
                var wn = new WeatherNow { City = "Москва", Temp = -3, Feels = -8, Code = 3, IsDay = true, Wind = 4, Humidity = 80, TodayMin = -7, TodayMax = -1 };
                string[] kinds = { "cloud", "snow", "sun", "rain", "cloud", "fog", "snow" };
                var now = DateTime.Now;
                for (int i = 0; i < 8; i++) wn.Hours.Add(new HourWeather { Time = now.AddHours(i).ToString("HH:00"), Temp = (-3 - i % 3) + "°", Kind = kinds[i % kinds.Length], At = now.AddHours(i) });
                string[] dn = { "Сегодня", "Пн", "Вт", "Ср", "Чт", "Пт", "Сб" };
                for (int i = 0; i < 7; i++) wn.Days.Add(new DayWeather { Name = dn[i], Kind = kinds[(i + 2) % kinds.Length], Min = -25 + i * 3, Max = -12 + i * 2 });
                AppHost.SetWeather(wn);
                var wv = new Isle.Views.WeatherView { Width = 860, Height = 400 };
                var host = new Window { WindowStyle = WindowStyle.None, AllowsTransparency = true, Background = Brushes.Black, Width = 880, Height = 420, Content = wv, ShowActivated = false, Left = 0, Top = 300 };
                host.Show();
                await Task.Delay(1500);
                SnapEl(wv, dir, "weather");
                host.Close();
                var ww = new Isle.Views.WelcomeWindow();
                ww.Show();
                await Task.Delay(1200);
                foreach (var st in new[] { 0, 1, 4, 11 })
                {
                    typeof(Isle.Views.WelcomeWindow).GetMethod("Go", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance).Invoke(ww, new object[] { st });
                    await Task.Delay(1500);
                    SnapEl((FrameworkElement)ww.Content, dir, "welcome-" + st);
                }
                ww.Close();
                log.AppendLine("ok");
            }
            catch (Exception ex) { log.AppendLine("ОШИБКА " + ex); }
            File.WriteAllText(Path.Combine(dir, "notif.txt"), log.ToString(), Encoding.UTF8);
            Application.Current.Shutdown();
        }
    }
}
