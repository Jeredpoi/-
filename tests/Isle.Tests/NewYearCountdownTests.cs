using System;
using Isle.Views;
using Xunit;

namespace Isle.Tests
{
    public class NewYearCountdownTests
    {
        [Theory]
        [InlineData(1, "день"), InlineData(2, "дня"), InlineData(4, "дня"), InlineData(5, "дней"), InlineData(11, "дней"),
         InlineData(14, "дней"), InlineData(21, "день"), InlineData(24, "дня"), InlineData(25, "дней"), InlineData(30, "дней")]
        public void DaysWordDeclines(int n, string word) => Assert.Equal(word, HomeView.DaysWord(n));

        [Fact]
        public void HiddenOutsideSeason()
        {
            Assert.False(HomeView.NewYearText(new DateTime(2026, 11, 30, 23, 59, 59)).Show);
            Assert.False(HomeView.NewYearText(new DateTime(2027, 1, 2, 0, 0, 0)).Show);
        }

        [Fact]
        public void CountsDaysAndClock()
        {
            var r = HomeView.NewYearText(new DateTime(2026, 12, 7, 18, 30, 15));
            Assert.True(r.Show);
            Assert.Equal("24 дня", r.Main);      // до 01.01.2027 00:00 — 24 дня 5:29:45
            Assert.Equal("05:29:45", r.Clock);
        }

        [Fact]
        public void LastDayAndNewYear()
        {
            Assert.Equal("Сегодня!", HomeView.NewYearText(new DateTime(2026, 12, 31, 23, 0, 0)).Main);
            Assert.Equal("00:59:59", HomeView.NewYearText(new DateTime(2026, 12, 31, 23, 0, 1)).Clock);
            var ny = HomeView.NewYearText(new DateTime(2027, 1, 1, 0, 0, 5));
            Assert.True(ny.Show);
            Assert.Equal("С Новым годом!", ny.Main);
        }
    }
}
