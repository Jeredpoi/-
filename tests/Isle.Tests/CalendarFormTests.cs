using System;
using Isle.Services;
using Isle.Views;
using Xunit;

namespace Isle.Tests
{
    public class CalendarFormTests
    {
        private static readonly DateTime Day = new(2026, 12, 31);

        [Fact]
        public void EndAfterMidnightGoesToNextDay()
        {
            Assert.Equal(Day.AddHours(19), CalendarView.TimedEnd(Day.AddHours(18), TimeSpan.FromHours(19), null));
            Assert.Equal(new DateTime(2027, 1, 1, 1, 0, 0), CalendarView.TimedEnd(Day.AddHours(23), TimeSpan.FromHours(1), null));
        }

        [Fact]
        public void EditKeepsLengthOfMultiDayEvent()
        {
            var trip = new CalEvent { Start = Day.AddHours(10), End = Day.AddDays(2).AddHours(12) };
            Assert.Equal(trip.End, CalendarView.TimedEnd(trip.Start, TimeSpan.FromHours(12), trip));
            // обычное событие через полночь длиннее не становится
            var night = new CalEvent { Start = Day.AddHours(23), End = Day.AddHours(25) };
            Assert.Equal(night.End, CalendarView.TimedEnd(night.Start, TimeSpan.FromHours(1), night));
            Assert.Equal(Day.AddHours(22), CalendarView.TimedEnd(Day.AddHours(20), TimeSpan.FromHours(22), night));
        }

        [Theory]
        [InlineData(0, "0 событий"), InlineData(1, "1 событие"), InlineData(3, "3 события"), InlineData(5, "5 событий"),
         InlineData(11, "11 событий"), InlineData(12, "12 событий"), InlineData(21, "21 событие"), InlineData(112, "112 событий"), InlineData(122, "122 события")]
        public void EventsDecline(int n, string text) => Assert.Equal(text, CalendarView.Events(n));
    }
}
