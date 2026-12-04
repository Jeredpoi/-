using System;
using System.Collections;
using System.IO;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using Isle.Overlays;
using Isle.Services;
using Isle.Views;

namespace Isle
{
    /// <summary>
    /// Стенд для проверки снимков: Isle.exe --bench &lt;папка&gt;. Запускается в GitHub Actions на Windows.
    /// Настоящей мышью и клавиатурой проходит сценарий «выделить → мозаика (маленькая, средняя, на весь экран) →
    /// перо → Enter (сохранение и полёт в чёлку)», отмечает время каждого этапа (bench-phases.txt) и выходит.
    /// Плавность считает workflow по записи экрана: сколько реально разных кадров в секунду было на каждом этапе.
    /// </summary>
    public static class Bench
    {
        private static void SnapAny(System.Windows.FrameworkElement v, string dir, string name)
        {
            v.UpdateLayout();
            double W = v.ActualWidth, H = v.ActualHeight, k = 2;
            var rtb = new System.Windows.Media.Imaging.RenderTargetBitmap((int)(W * k), (int)(H * k), 96 * k, 96 * k, System.Windows.Media.PixelFormats.Pbgra32);
            var dv = new System.Windows.Media.DrawingVisual();
            using (var dc = dv.RenderOpen()) dc.DrawRectangle(new System.Windows.Media.SolidColorBrush(System.Windows.Media.Color.FromRgb(150, 160, 175)), null, new System.Windows.Rect(0, 0, W, H));
            rtb.Render(dv); rtb.Render(v);
            var enc = new System.Windows.Media.Imaging.PngBitmapEncoder(); enc.Frames.Add(System.Windows.Media.Imaging.BitmapFrame.Create(rtb));
            using var fs = System.IO.File.Create(System.IO.Path.Combine(dir, name + ".png")); enc.Save(fs);
        }

        [DllImport("user32.dll")] private static extern bool SetCursorPos(int x, int y);
        [DllImport("user32.dll")] private static extern void mouse_event(uint flags, int dx, int dy, uint data, UIntPtr extra);
        [DllImport("user32.dll")] private static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
        private const uint LeftDown = 0x0002, LeftUp = 0x0004, KeyUp = 0x0002;

        private static StreamWriter _phases;
        private static void Phase(string name)
        {
            // абсолютное время (UTC, мс) — workflow сопоставит его с началом записи экрана
            _phases.WriteLine(DateTime.UtcNow.ToString("O") + "\t" + name);
            _phases.Flush();
            Journal.Info("bench", "этап: " + name);
        }

        /// <summary>
        /// Isle.exe --weather-bench &lt;папка&gt;: показывает вкладку «Погода» с выдуманными данными и тремя городами
        /// (Москва · Майами · Сочи), снимает PNG: weather-1-main.png, weather-2-city.png, weather-3-city.png — и выходит.
        /// </summary>
        public static async Task WeatherShotAsync(string dir)
        {
            Directory.CreateDirectory(dir);
            try
            {
                var s = AppSettings.Current;
                s.City = "Москва"; s.Latitude = 55.7558; s.Longitude = 37.6173;
                s.Cities = new System.Collections.Generic.List<SavedCity>
                {
                    new() { Name = "Москва", Latitude = 55.7558, Longitude = 37.6173 },
                    new() { Name = "Майами", Latitude = 25.76, Longitude = -80.19 },
                    new() { Name = "Сочи", Latitude = 43.6, Longitude = 39.73 },
                };
                WeatherView.TestPrimary = FakeWeather("Москва", 12, 61, 0.6, "Около 02:00 начнётся дождь, до 04:00", 2);
                WeatherView.TestLoader = async c =>
                {
                    await Task.Delay(150);
                    return c.Name == "Майами" ? FakeWeather("Майами", 29, 2, 0, "Осадков в ближайшие 24 часа не ожидается", 9)
                                              : FakeWeather("Сочи", 18, 3, 0, "Дождь закончится около 03:00", 4);
                };
                var view = new WeatherView { Width = 780, Height = 360 };
                var win = new Window
                {
                    Width = 820, Height = 400, Background = new SolidColorBrush(Color.FromRgb(0x0E, 0x0E, 0x11)), WindowStyle = WindowStyle.None,
                    Content = new Border { Padding = new Thickness(20), Child = view }, Left = 40, Top = 40, ShowInTaskbar = false
                };
                win.Show();
                view.OnShown();
                await Task.Delay(1800);
                Snap(win, Path.Combine(dir, "weather-1-main.png"));
                view.SelectCity(1);
                await Task.Delay(1800);
                Snap(win, Path.Combine(dir, "weather-2-city.png"));
                view.SelectCity(2);
                await Task.Delay(1800);
                Snap(win, Path.Combine(dir, "weather-3-city.png"));
                win.Close();
            }
            catch (Exception ex) { Journal.Error("bench", ex); }
            finally { }
        }

        private static void Snap(Window w, string path)
        {
            var dev = PresentationSource.FromVisual(w)?.CompositionTarget?.TransformToDevice ?? Matrix.Identity;
            var rtb = new System.Windows.Media.Imaging.RenderTargetBitmap((int)(w.ActualWidth * dev.M11), (int)(w.ActualHeight * dev.M22), 96 * dev.M11, 96 * dev.M22, PixelFormats.Pbgra32);
            rtb.Render(w);
            var enc = new System.Windows.Media.Imaging.PngBitmapEncoder();
            enc.Frames.Add(System.Windows.Media.Imaging.BitmapFrame.Create(rtb));
            using var f = File.Create(path);
            enc.Save(f);
        }

        private static WeatherNow FakeWeather(string city, double temp, int code, double precip, string rain, double uv)
        {
            var now = DateTime.Now;
            var w = new WeatherNow
            {
                City = city, Temp = temp, Feels = temp - 3, Wind = 4.2, WindDeg = 225, WindGust = 9.5, Precip = precip, Pressure = 1012, CloudCover = 70, Humidity = 64,
                Code = code, IsDay = true, TodayMin = temp - 6, TodayMax = temp + 3, ForecastNow = now, UvIndex = uv, RainSummary = rain,
                Sunrise = now.Date.AddHours(6.5), Sunset = now.Date.AddHours(18.5)
            };
            for (int i = 0; i < 8; i++)
                w.Hours.Add(new HourWeather { Time = i == 0 ? "Сейчас" : now.AddHours(i).ToString("HH:00"), Temp = WeatherService.Deg(temp - i % 3) + "°", At = now.AddHours(i), Kind = Helpers.WeatherGlyph.KindFor(code, true, temp, 4), PrecipitationProbability = 20 });
            for (int i = 0; i < 7; i++)
                w.Days.Add(new DayWeather { Name = i == 0 ? "Сегодня" : now.AddDays(i).ToString("ddd"), Kind = Helpers.WeatherGlyph.KindFor(code, true, temp, 4), Min = temp - 6, Max = temp + 2 + i % 3, BarLeft = 10 + i * 6, BarWidth = 90, Precip = i % 2, PrecipProbability = 30 });
            return w;
        }

        public static async Task RunAsync(MainWindow w, string dir)
        {
            System.IO.Directory.CreateDirectory(dir);
            await System.Threading.Tasks.Task.Delay(1200);
            void Err(string n, System.Exception ex) => System.IO.File.WriteAllText(System.IO.Path.Combine(dir, n + "-error.txt"), ex.ToString());
            try { MixerShot(dir); } catch (System.Exception ex) { Err("mixer", ex); }
            try
            {
                var cv = Isle.Views.ControlsView.BenchLoad(23, 61, 18, 3.1 * 1024 * 1024, 0.4 * 1024 * 1024);
                var host = new System.Windows.Window { WindowStyle = System.Windows.WindowStyle.None, AllowsTransparency = true, Background = System.Windows.Media.Brushes.Black, Width = 900, Height = 470, Content = cv, ShowActivated = false, Left = 0, Top = 300 };
                host.Show(); await System.Threading.Tasks.Task.Delay(900);
                SnapAny(cv, dir, "controls-load"); host.Close();
                var pill = Isle.Helpers.LoadStrip.Still(new Isle.Services.LoadSnapshot(32, 61, 18, 2.6 * 1024 * 1024, 0));
                var h2 = new System.Windows.Window { WindowStyle = System.Windows.WindowStyle.None, AllowsTransparency = true, Background = System.Windows.Media.Brushes.Gray, SizeToContent = System.Windows.SizeToContent.WidthAndHeight, Content = pill, ShowActivated = false, Left = 0, Top = 300 };
                h2.Show(); await System.Threading.Tasks.Task.Delay(700);
                SnapAny(pill, dir, "pill-load"); h2.Close();
            }
            catch (System.Exception ex) { Err("load", ex); }
            try { await WeatherShotAsync(dir); } catch (System.Exception ex) { Err("weather", ex); }
            await BenchSnow.RunAsync(w, dir);
            return;

            Directory.CreateDirectory(dir);
            _phases = new StreamWriter(Path.Combine(dir, "bench-phases.txt"), false, new UTF8Encoding(false));
            try
            {
                AppSettings.Current.WelcomeShown = true;
                AppSettings.Current.SaveScreenshots = true;
                await Task.Delay(3500);
                var backdrop = ShowBackdrop();
                await Task.Delay(1500);

                int sw = (int)SystemParameters.PrimaryScreenWidth, sh = (int)SystemParameters.PrimaryScreenHeight;
                var dev = PresentationSource.FromVisual(w)?.CompositionTarget?.TransformToDevice ?? Matrix.Identity;
                int W = (int)(sw * dev.M11), H = (int)(sh * dev.M22); // пиксели экрана
                Journal.Info("bench", "экран " + W + "×" + H + " px, масштаб " + dev.M11);

                Phase("open");
                _ = Tools.RegionShot();
                var overlay = await WaitOverlay();
                Phase("idle");
                if (overlay == null) { Phase("error: слой не открылся"); return; }
                await Task.Delay(700);

                Phase("select");
                await Drag((int)(W * 0.04), (int)(H * 0.05), (int)(W * 0.96), (int)(H * 0.88), 900);
                Phase("idle");
                await Task.Delay(1000);

                if (!await ClickTool(overlay, "Mosaic")) { Phase("error: нет кнопки мозаики"); return; }
                await Task.Delay(500);

                Phase("mosaic-small");
                await Drag((int)(W * 0.10), (int)(H * 0.10), (int)(W * 0.10) + 260, (int)(H * 0.10) + 60, 1500);
                Phase("idle");
                await Task.Delay(700);
                Phase("mosaic-medium");
                await Drag((int)(W * 0.15), (int)(H * 0.25), (int)(W * 0.55), (int)(H * 0.55), 1800);
                Phase("idle");
                await Task.Delay(700);
                Phase("mosaic-big");
                await Drag((int)(W * 0.06), (int)(H * 0.08), (int)(W * 0.94), (int)(H * 0.84), 2400);
                Phase("idle");
                await Task.Delay(700);

                if (await ClickTool(overlay, "Pen"))
                {
                    await Task.Delay(400);
                    Phase("pen");
                    await Squiggle((int)(W * 0.3), (int)(H * 0.6), (int)(W * 0.4), 1500);
                    Phase("idle");
                    await Task.Delay(600);
                }

                Phase("save");
                keybd_event(0x0D, 0, 0, UIntPtr.Zero);
                keybd_event(0x0D, 0, KeyUp, UIntPtr.Zero);
                await Task.Delay(1600); // полёт ~1.1 с
                Phase("idle");
                await Task.Delay(1900);
                backdrop.Close(); // фон на весь экран прячет чёлку (полноэкранный режим) — плашки снимаем без него
                await Task.Delay(1500);
                Phase("toast-ok");
                ToastBus.Show(new Toast { Kind = ToastKind.Success, Title = "Снимок скопирован", Subtitle = "Сохранён в Изображения\\Isle", Icon = Icons.Check, Important = true, Duration = TimeSpan.FromSeconds(1.6) });
                await Task.Delay(1800);
                Phase("toast-err");
                ToastBus.Show(new Toast { Kind = ToastKind.Error, Title = "Не удалось сохранить", Subtitle = "Нет доступа к папке", Icon = Icons.Info, Important = true, Duration = TimeSpan.FromSeconds(1.6) });
                await Task.Delay(1800);
                Phase("idle");
                await DanceSheets(dir);
                MixerShot(dir);
                Journal.Info("bench", "память перед уборкой: " + (Environment.WorkingSet >> 20) + " МБ, управляемая " + (GC.GetTotalMemory(false) >> 20) + " МБ");
                Helpers.MemoryTrim.Now("стенд");
                await Task.Delay(500);
                Phase("done");
            }
            catch (Exception ex)
            {
                File.WriteAllText(Path.Combine(dir, "error.txt"), ex.ToString());
                Phase("error: " + ex.Message);
            }
            finally
            {
                _phases.Dispose();
                Journal.Flush();
                try
                {
                    // весь журнал — рядом с результатами (на стенде в нём нет ничего личного)
                    if (File.Exists(Journal.PathNow)) File.Copy(Journal.PathNow, Path.Combine(dir, "isle.log"), true);
                }
                catch { }
                File.WriteAllText(Path.Combine(dir, "done.txt"), DateTime.UtcNow.ToString("O"));
                Application.Current.Shutdown();
            }
        }

        /// <summary>Микшер громкости программ с выдуманными сессиями (без аудиосистемы) — mixer.png: проверить вид панели.</summary>
        public static void MixerShot(string dir)
        {
            try
            {
                var panel = new Views.MixerPanel();
                panel.ShowFake(new[]
                {
                    new Views.MixerItem { Key = "chrome", Name = "Браузер", Volume = 80, Peak = 0.62 },
                    new Views.MixerItem { Key = "aimp", Name = "AIMP", Volume = 45, Peak = 0.35 },
                    new Views.MixerItem { Key = "telegram", Name = "Telegram", Volume = 100, Peak = 0.0, Active = false },
                    new Views.MixerItem { Key = "discord", Name = "Discord", Volume = 60, Muted = true, Peak = 0.0 },
                    new Views.MixerItem { Key = "system", Name = "Системные звуки", Volume = 30 },
                });
                var card = new Border { Style = (Style)Application.Current.FindResource("CardBox"), Padding = new Thickness(14, 10, 14, 10), Child = panel, Width = 560, Height = 290 };
                var host = new Grid { Background = (Brush)Application.Current.FindResource("Plate"), Width = 600, Height = 330 };
                host.Children.Add(card);
                host.Measure(new Size(600, 330));
                host.Arrange(new Rect(0, 0, 600, 330));
                host.UpdateLayout();
                var rtb = new System.Windows.Media.Imaging.RenderTargetBitmap(1200, 660, 192, 192, PixelFormats.Pbgra32);
                rtb.Render(host);
                var enc = new System.Windows.Media.Imaging.PngBitmapEncoder();
                enc.Frames.Add(System.Windows.Media.Imaging.BitmapFrame.Create(rtb));
                using var fs = File.Create(Path.Combine(dir, "mixer.png"));
                enc.Save(fs);
            }
            catch (Exception ex) { File.WriteAllText(Path.Combine(dir, "mixer-error.txt"), ex.ToString()); }
        }

        /// <summary>Каждый танец Клоди — полоска из 10 кадров (по 120 мс) в dance-NN.png: проверить, как он выглядит.</summary>
        private static async Task DanceSheets(string dir)
        {
            try
            {
                var buddy = new Isle.Helpers.Character { Mood = Isle.Helpers.Mood.Music, FollowCursor = false, Bpm = 120, Energy = 0.5 };
                var stage = new Border { Width = 160, Height = 110, Background = new SolidColorBrush(Color.FromRgb(0x14, 0x14, 0x18)),
                    Child = new Viewbox { Child = buddy, Margin = new Thickness(40, 22, 40, 18) } };
                var win = new Window { Content = stage, SizeToContent = SizeToContent.WidthAndHeight, WindowStyle = WindowStyle.None, ShowInTaskbar = false, ShowActivated = false, Left = -4000, Top = -4000 };
                win.Show();
                for (int d = 0; d < Isle.Helpers.Character.DanceCount; d++)
                {
                    buddy.ForceDance(d);
                    var sheet = new System.Windows.Media.Imaging.RenderTargetBitmap(160 * 10, 110, 96, 96, PixelFormats.Pbgra32);
                    var dv = new DrawingVisual();
                    using (var dc = dv.RenderOpen())
                        for (int f = 0; f < 10; f++)
                        {
                            await Task.Delay(120);
                            stage.UpdateLayout();
                            var one = new System.Windows.Media.Imaging.RenderTargetBitmap(160, 110, 96, 96, PixelFormats.Pbgra32);
                            one.Render(stage);
                            dc.DrawImage(one, new Rect(f * 160, 0, 160, 110));
                        }
                    sheet.Render(dv);
                    var enc = new System.Windows.Media.Imaging.PngBitmapEncoder();
                    enc.Frames.Add(System.Windows.Media.Imaging.BitmapFrame.Create(sheet));
                    using var fs = File.Create(Path.Combine(dir, "dance-" + d.ToString("00") + ".png"));
                    enc.Save(fs);
                }
                win.Close();
            }
            catch (Exception ex) { Journal.Warn("bench", "кадры танцев: " + ex.Message); }
        }

        /// <summary>Фон на весь экран: пёстрые строки «текста», чтобы мозаике было что закрывать.</summary>
        private static Window ShowBackdrop()
        {
            var rnd = new Random(7);
            var panel = new WrapPanel { Margin = new Thickness(20) };
            Color[] cols = { Colors.White, Colors.Gold, Colors.LightSkyBlue, Colors.LightGreen, Colors.Salmon, Colors.Plum };
            for (int i = 0; i < 900; i++)
                panel.Children.Add(new TextBlock
                {
                    Text = new string((char)('А' + rnd.Next(32)), 2 + rnd.Next(9)), FontSize = 12 + rnd.Next(20),
                    Foreground = new SolidColorBrush(cols[rnd.Next(cols.Length)]), Margin = new Thickness(6, 3, 6, 3)
                });
            var win = new Window
            {
                WindowStyle = WindowStyle.None, ResizeMode = ResizeMode.NoResize, WindowState = WindowState.Maximized,
                Background = new LinearGradientBrush(Color.FromRgb(0x14, 0x1E, 0x30), Color.FromRgb(0x30, 0x14, 0x24), 45),
                Content = panel, ShowInTaskbar = false
            };
            win.Show();
            return win;
        }

        private static async Task<object> WaitOverlay()
        {
            var f = typeof(CaptureOverlay).GetField("_open", BindingFlags.NonPublic | BindingFlags.Static);
            for (int i = 0; i < 60; i++)
            {
                var o = f?.GetValue(null);
                if (o is Window win && win.IsLoaded) return o;
                await Task.Delay(100);
            }
            return null;
        }

        /// <summary>Нажать кнопку инструмента на панели пометок настоящим кликом.</summary>
        private static async Task<bool> ClickTool(object overlay, string mark)
        {
            var f = typeof(CaptureOverlay).GetField("_markButtons", BindingFlags.NonPublic | BindingFlags.Instance);
            if (f?.GetValue(overlay) is not IDictionary dict) return false;
            foreach (DictionaryEntry e in dict)
            {
                if (e.Key.ToString() != mark || e.Value is not FrameworkElement b) continue;
                var c = b.PointToScreen(new Point(b.ActualWidth / 2, b.ActualHeight / 2));
                SetCursorPos((int)c.X, (int)c.Y);
                await Task.Delay(120);
                mouse_event(LeftDown, 0, 0, 0, UIntPtr.Zero);
                await Task.Delay(40);
                mouse_event(LeftUp, 0, 0, 0, UIntPtr.Zero);
                return true;
            }
            return false;
        }

        /// <summary>Перетаскивание настоящей мышью: ~125 движений в секунду, как у обычной мыши.</summary>
        private static async Task Drag(int x0, int y0, int x1, int y1, int ms)
        {
            SetCursorPos(x0, y0);
            await Task.Delay(80);
            mouse_event(LeftDown, 0, 0, 0, UIntPtr.Zero);
            var t = System.Diagnostics.Stopwatch.StartNew();
            while (t.ElapsedMilliseconds < ms)
            {
                double u = t.ElapsedMilliseconds / (double)ms;
                u = u < 0.5 ? 2 * u * u : 1 - Math.Pow(-2 * u + 2, 2) / 2;
                SetCursorPos((int)(x0 + (x1 - x0) * u), (int)(y0 + (y1 - y0) * u));
                await Task.Delay(8);
            }
            SetCursorPos(x1, y1);
            await Task.Delay(60);
            mouse_event(LeftUp, 0, 0, 0, UIntPtr.Zero);
        }

        private static async Task Squiggle(int x0, int y0, int width, int ms)
        {
            SetCursorPos(x0, y0);
            await Task.Delay(60);
            mouse_event(LeftDown, 0, 0, 0, UIntPtr.Zero);
            var t = System.Diagnostics.Stopwatch.StartNew();
            while (t.ElapsedMilliseconds < ms)
            {
                double u = t.ElapsedMilliseconds / (double)ms;
                SetCursorPos(x0 + (int)(width * u), y0 + (int)(Math.Sin(u * 18) * 60));
                await Task.Delay(8);
            }
            mouse_event(LeftUp, 0, 0, 0, UIntPtr.Zero);
        }
    }
}
