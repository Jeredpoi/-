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
                w.ShowSampleNotification("Связь с телефоном", "Аня", "Sticker", appId: "Microsoft.YourPhone_8wekyb3d8bbwe!YourPhoneNotifications_ph.telegra.Telegraph", count: 3);
                await Task.Delay(1200);
                SnapEl((FrameworkElement)w.Content, dir, "notif-phone-telegram");
                await Task.Delay(6000);
                w.ShowSampleNotification("Telegram Desktop", "Кент", "Глянь, что нашёл — это прям бомба, надо срочно обсудить вечером, ты свободен?", appId: "TelegramDesktop.TelegramDesktop.Store_t4vzpbs5pq2kg!Telegram.TelegramDesktop.Store");
                await Task.Delay(1200);
                SnapEl((FrameworkElement)w.Content, dir, "notif-desktop");
                await Task.Delay(6000);
                w.ShowSampleNotification("Связь с телефоном", "Мама", "Позвони, как сможешь", appId: "Microsoft.YourPhone_8wekyb3d8bbwe!YourPhoneNotifications_com.foo.coolchat");
                await Task.Delay(1200);
                SnapEl((FrameworkElement)w.Content, dir, "notif-monogram");
                log.AppendLine("ok");
            }
            catch (Exception ex) { log.AppendLine("ОШИБКА " + ex); }
            File.WriteAllText(Path.Combine(dir, "notif.txt"), log.ToString(), Encoding.UTF8);
            Application.Current.Shutdown();
        }
    }
}
