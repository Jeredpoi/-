using System;
using System.Linq;
using Isle.Helpers;
using Isle.Services;
using Xunit;

namespace Isle.Tests
{
    public class LoadAndSnowTests
    {
        [Theory]
        // игры
        [InlineData(@"D:\SteamLibrary\steamapps\common\Deadlock\game\bin\win64\deadlock.exe", "SDL_app", true, false, false, true)]
        [InlineData(@"C:\Games\Tanki\win64\WorldOfTanks.exe", "App", true, false, true, true)]      // знает Windows
        [InlineData(@"C:\Games\Some\game.exe", "UnityWndClass", true, false, false, true)]          // движок на весь экран
        [InlineData(@"C:\Games\Some\game.exe", "Whatever", true, true, false, true)]                // эксклюзивный полный экран
        [InlineData(@"C:\Program Files (x86)\Steam\steamapps\common\Terraria\Terraria.exe", "x", false, false, false, true)] // игра в окне
        // не игры
        [InlineData(@"C:\Program Files\Mozilla Firefox\firefox.exe", "MozillaWindowClass", true, false, false, false)]
        [InlineData(@"C:\Users\u\AppData\Roaming\Telegram Desktop\Telegram.exe", "Qt", true, false, true, false)] // Windows ошибочно считает игрой
        [InlineData(@"C:\Program Files (x86)\Steam\steamapps\common\wallpaper_engine\wallpaper64.exe", "x", true, false, false, false)]
        [InlineData(@"C:\Tools\tool.exe", "SDL_app", false, false, false, false)]                   // обычное окно программы
        [InlineData("", "", true, false, false, false)]
        public void GameIsRecognised(string path, string cls, bool full, bool exclusive, bool known, bool expected) =>
            Assert.Equal(expected, GameDetector.Classify(path, cls, full, exclusive, known));

        [Fact]
        public void TrimCutsWideTransparentPadding()
        {
            static System.Windows.Media.Imaging.BitmapSource Img(int size, int content)
            {
                var px = new byte[size * size * 4]; int o = (size - content) / 2;
                for (int y = o; y < o + content; y++) for (int x = o; x < o + content; x++) for (int c = 0; c < 4; c++) px[(y * size + x) * 4 + c] = 255;
                return System.Windows.Media.Imaging.BitmapSource.Create(size, size, 96, 96, System.Windows.Media.PixelFormats.Pbgra32, null, px, size * 4);
            }
            var small = Assert.IsAssignableFrom<System.Windows.Media.Imaging.BitmapSource>(Isle.Services.NotificationApps.Trim(Img(64, 16)));
            Assert.InRange(small.PixelWidth, 16, 20);
            var normal = Img(64, 56);
            Assert.Same(normal, Isle.Services.NotificationApps.Trim(normal));
        }

        [Fact]
        public void LoadGetsRedderAsItGrows()
        {
            Assert.Equal(LoadStrip.LoadColor(0), LoadStrip.LoadColor(60));
            Assert.True(LoadStrip.LoadColor(70).B < 0x90, "на 70 % цифра уже заметно окрашена");
            for (int p = 71; p <= 100; p++)
                Assert.True(LoadStrip.LoadColor(p).G <= LoadStrip.LoadColor(p - 1).G, "зелёного не должно прибавляться: " + p);
            Assert.True(LoadStrip.LoadColor(100).G < 100 && LoadStrip.LoadColor(100).R == 255);
        }

        [Fact]
        public void IslandSnowIsEvenOnBothSides()
        {
            // любые 20 снежинок подряд делятся между половинами кромки почти поровну
            double x = 0.5;
            var xs = Enumerable.Range(0, 2000).Select(_ => x = SnowFall.NextSpread(x)).ToArray();
            for (int i = 0; i + 20 <= xs.Length; i++)
                Assert.InRange(xs.Skip(i).Take(20).Count(v => v < 0.5), 8, 12);
            // и за жизнь снежинки (~4 с) ветерок не уносит её дальше пары десятков точек
            for (double t0 = 0; t0 < 120; t0 += 0.5)
            {
                double shift = 0;
                for (double t = t0; t < t0 + 4; t += 0.02) shift += SnowFall.IslandBreeze(t) * 0.02;
                Assert.InRange(Math.Abs(shift), 0, 15);
            }
        }
    }
}
