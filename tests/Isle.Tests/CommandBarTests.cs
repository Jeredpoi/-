using System;
using System.Collections.Generic;
using System.Linq;
using System.Windows;
using System.Windows.Controls;
using Isle.Services;
using Isle.Views;
using Xunit;

namespace Isle.Tests
{
    /// <summary>Поиск Alt+Пробел: псевдонимы, раскладка, порядок выдачи, сборка каталога и поле ввода.</summary>
    public class CommandBarTests
    {
        private static readonly List<AppCatalog.Entry> Apps = AppCatalog.Merge(
            new[]
            {
                ("Диспетчер задач", @"C:\Start\System Tools\Task Manager.lnk"),
                ("Visual Studio Code", @"C:\Start\Visual Studio Code.lnk"),
                ("Vulkan Caps Viewer", @"C:\Start\Vulkan Caps Viewer.lnk"),
                ("PyCharm 2025.3.3", @"C:\Start\PyCharm 2025.3.3.lnk"),
                ("Steam", @"C:\Start\Steam.lnk"),
                ("7-Zip Help", @"C:\Start\7-Zip Help.lnk"),
                ("Подробности", @"C:\Start\Подробности.lnk"),
                ("Uninstall Node.js", @"C:\Start\Uninstall Node.js.lnk"),
            },
            new[]
            {
                ("Калькулятор", "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"),
                ("Календарь", "microsoft.windowscommunicationsapps_8wekyb3d8bbwe!microsoft.windowslive.calendar"),
                ("Ёлочка", "Vendor.Tree_1!App"),
                ("Блокнот", "Microsoft.WindowsNotepad_8wekyb3d8bbwe!App"),
                ("Настройки", "windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel"),
                ("Командная строка", @"{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\cmd.exe"),
                ("Microsoft Store", "Microsoft.WindowsStore_8wekyb3d8bbwe!App"),
                ("Get Help", "Microsoft.GetHelp_8wekyb3d8bbwe!App"),
                ("Подробности", "https://example.com/"),
                ("STEAM", @"{7C5A40EF-A0FB-4BFC-874A-C0F2E0B9FA8E}\Steam\Steam.exe"),
                ("Dota 2", "steam://rungameid/570"),
                ("Uninstall", @"D:\MuMu\uninstall.exe"),
            }, @"C:\Windows\explorer.exe");

        private static List<string> Find(string q)
        {
            string ql = AppSearch.Norm(q), other = AppSearch.OtherLayout(q);
            return Apps.Select(a => (a.Name, S: AppSearch.Score(a.Names, ql, other))).Where(x => x.S > 0)
                .OrderByDescending(x => x.S).ThenBy(x => x.Name.Length).Select(x => x.Name).ToList();
        }

        [Theory]
        [InlineData("калькулятор", "Калькулятор")]
        [InlineData("кальк", "Калькулятор")]
        [InlineData("calc", "Калькулятор")]
        [InlineData("rfkmr", "Калькулятор")]
        [InlineData("rfkmrekznjh", "Калькулятор")]
        [InlineData("сфдс", "Калькулятор")]
        [InlineData("клькулятор", "Калькулятор")]
        [InlineData("notepad", "Блокнот")]
        [InlineData("task manager", "Диспетчер задач")]
        [InlineData("cmd", "Командная строка")]
        [InlineData("магазин", "Microsoft Store")]
        [InlineData("settings", "Параметры Windows")]
        [InlineData("explorer", "Проводник")]
        [InlineData("ghjdjlybr", "Проводник")]
        [InlineData("елочка", "Ёлочка")]
        [InlineData("`kjxrf", "Ёлочка")]
        [InlineData("vsc", "Visual Studio Code")]
        [InlineData("code studio", "Visual Studio Code")]
        public void FindsFirst(string query, string expected) => Assert.Equal(expected, Find(query).FirstOrDefault());

        [Fact]
        public void ScatteredLettersAreNotAMatch()
        {
            Assert.DoesNotContain("Vulkan Caps Viewer", Find("vape"));   // буквы есть, но разбросаны по всему имени
            Assert.DoesNotContain("Visual Studio Code", Find("vide"));
            Assert.Equal(0, AppSearch.One("калькулятор", "котр"));
        }

        [Fact]
        public void BetterMatchScoresHigher()
        {
            var s = new[] { ("код", "код"), ("код", "код города"), ("код", "мой код"), ("код", "декодер") }.Select(x => AppSearch.One(x.Item2, x.Item1)).ToArray();
            Assert.True(s[0] > s[1] && s[1] > s[2] && s[2] > s[3] && s[3] > 0);
        }

        [Theory]
        [InlineData("2+2*3", "8")]
        [InlineData("(2+2)*3", "12")]
        [InlineData("2^3^2", "512")]
        [InlineData("-5+10", "5")]
        [InlineData("50%*4", "2")]
        [InlineData("2×3", "6")]
        [InlineData("10/4", "2,5")]
        public void QuickCalcEvaluates(string expr, string expected)
        {
            Assert.True(QuickCalc.TryEval(expr, out var r));
            Assert.Equal(expected, r.Replace('.', ','));
        }

        [Theory]
        [InlineData("1/0")]
        [InlineData("2+")]
        [InlineData("(2+3")]
        [InlineData("abc+1")]
        [InlineData("PyCharm 2025.3.3")]
        [InlineData("2025")]
        [InlineData("2+2; drop")]
        public void QuickCalcRejectsGarbage(string expr) => Assert.False(QuickCalc.TryEval(expr, out _));

        [Fact]
        public void FrequentAndRecentRankHigher()
        {
            var now = new DateTime(2026, 6, 1, 12, 0, 0, DateTimeKind.Utc);
            long day = now.AddHours(-2).Ticks, old = now.AddDays(-90).Ticks;
            Assert.Equal(0, AppSearch.Boost(0, day, now));
            Assert.True(AppSearch.Boost(10, day, now) > AppSearch.Boost(10, old, now));
            Assert.True(AppSearch.Boost(10, day, now) > AppSearch.Boost(1, day, now));
            Assert.True(AppSearch.Boost(10000, day, now) <= 15);
            Assert.True(AppSearch.Frecency(5, day, now) > AppSearch.Frecency(5, old, now));
            Assert.True(AppSearch.Frecency(1, old, now) > AppSearch.Frecency(0, old, now) - 1);
        }

        [Fact]
        public void HighlightsMatchedLetters()
        {
            Assert.Equal(new[] { (0, 4) }, AppSearch.MatchRanges("Steam", "stea", null).ToArray());
            Assert.Equal(new[] { (0, 1), (7, 1), (14, 1) }, AppSearch.MatchRanges("Visual Studio Code", "vsc", null).ToArray());
            Assert.Equal(new[] { (0, 1) }, AppSearch.MatchRanges("Калькулятор", "к", null).ToArray());
            Assert.Empty(AppSearch.MatchRanges("Steam", "xyz", null));
            Assert.Equal(new[] { (0, 13) }, AppSearch.MatchRanges("Visual Studio Code", "visual studio", null).ToArray());
        }

        [Fact]
        public void ExpressionIsStillCalculated()
        {
            Assert.True(HomeView.TryCalc("2+2*3", out var r));
            Assert.Equal("8", r);
            Assert.Empty(Find("2+2*3"));
            Assert.Null(AppSearch.OtherLayout("2+2*3"));
        }

        [Fact]
        public void CatalogHasNoRepeatsAndNoJunk()
        {
            var names = Apps.Select(a => a.Name).ToList();
            Assert.Equal(@"C:\Start\Steam.lnk", Assert.Single(Apps, a => a.Name.Equals("steam", StringComparison.OrdinalIgnoreCase)).Path);
            foreach (var junk in new[] { "7-Zip Help", "Uninstall", "Uninstall Node.js", "Подробности" }) Assert.DoesNotContain(junk, names);
            Assert.Contains("Get Help", names);
            Assert.Equal("steam://rungameid/570", Apps.Single(a => a.Name == "Dota 2").Path);
            Assert.Equal(@"shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App", Apps.Single(a => a.Name == "Калькулятор").Path);
        }

        [Fact]
        public void FileNameYoEqualsYe()
        {
            Assert.Equal(900, FileIndex.ScoreName("Отчёт.docx", "отчет"));
            Assert.Equal(0, FileIndex.ScoreName("Отчёт.docx", "счет"));
        }

        [Fact]
        public void CaretStandsAtTheStartOfTheHint()
        {
            Exception error = null;
            var t = new System.Threading.Thread(() =>
            {
                try
                {
                    var field = CommandBarWindow.BuildField(out var box);
                    var hint = field.Children.OfType<TextBlock>().Single();
                    void Layout() { field.Measure(new Size(522, 100)); field.Arrange(new Rect(0, 0, 522, field.DesiredSize.Height)); field.UpdateLayout(); }
                    double X() => box.TranslatePoint(box.GetRectFromCharacterIndex(0).TopLeft, field).X;
                    Layout();
                    double hintX = hint.TranslatePoint(new Point(0, 0), field).X, height = field.ActualHeight;
                    Assert.Equal(54, hintX, 1);
                    Assert.Equal(hintX, X(), 1);
                    box.Text = "к"; Layout();
                    Assert.Equal(hintX, X(), 1);
                    Assert.Equal(Visibility.Hidden, hint.Visibility);
                    Assert.Equal(height, field.ActualHeight);
                    // длинный запрос прокручивается внутри поля
                    box.Text = new string('ш', 300); Layout();
                    Assert.True(box.ActualWidth <= 522 - 54 - 16 + 2.01);
                    box.CaretIndex = 300; box.ScrollToHorizontalOffset(double.MaxValue); Layout();
                    Assert.True(box.HorizontalOffset > 0);
                    box.Text = ""; Layout();
                    Assert.Equal(Visibility.Visible, hint.Visibility);
                    Assert.Equal(hintX, X(), 1);
                }
                catch (Exception ex) { error = ex; }
            });
            t.SetApartmentState(System.Threading.ApartmentState.STA);
            t.Start();
            t.Join();
            Assert.True(error == null, error?.ToString());
        }
    }
}
