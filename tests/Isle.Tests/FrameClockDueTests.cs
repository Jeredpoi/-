using Isle.Helpers;
using Xunit;

namespace Isle.Tests
{
    public class FrameClockDueTests
    {
        [Fact]
        public void ZeroIntervalFiresEveryFrame()
        {
            double acc = 0;
            for (int i = 0; i < 5; i++) Assert.True(FrameClock.Due(ref acc, 0.016, 0));
        }

        [Fact]
        public void FiresOncePerIntervalAndResetsAccumulator()
        {
            double acc = 0;
            int fired = 0;
            // 60 кадров по 1/60 с при интервале 100 мс: примерно 10 срабатываний за секунду
            for (int i = 0; i < 60; i++) if (FrameClock.Due(ref acc, 1.0 / 60, 100)) fired++;
            Assert.InRange(fired, 9, 11);
        }

        [Fact]
        public void AccumulatorIsZeroAfterFiring()
        {
            double acc = 0;
            Assert.True(FrameClock.Due(ref acc, 0.2, 100));
            Assert.Equal(0, acc);
        }

        [Fact]
        public void ShortFrameDoesNotFireButKeepsAccumulating()
        {
            double acc = 0;
            Assert.False(FrameClock.Due(ref acc, 0.01, 100));
            Assert.Equal(0.01, acc, 6);
        }
    }
}

namespace Isle.Tests
{
    public class ReminderDelayTests
    {
        private static readonly System.DateTime Now = new(2026, 1, 1, 12, 0, 0);

        [Fact] public void NoRemindersGivesThirtySeconds() => Assert.Equal(System.TimeSpan.FromSeconds(30), Isle.Services.ReminderService.NextDelay(null, Now));
        [Fact] public void DueSoonIsClampedToHalfSecond() => Assert.Equal(System.TimeSpan.FromMilliseconds(500), Isle.Services.ReminderService.NextDelay(Now.AddMilliseconds(100), Now));
        [Fact] public void OverdueIsClampedToHalfSecond() => Assert.Equal(System.TimeSpan.FromMilliseconds(500), Isle.Services.ReminderService.NextDelay(Now.AddMinutes(-3), Now));
        [Fact] public void FarAwayIsClampedToThirtySeconds() => Assert.Equal(System.TimeSpan.FromSeconds(30), Isle.Services.ReminderService.NextDelay(Now.AddHours(2), Now));
        [Fact] public void MidRangeIsExact() => Assert.Equal(System.TimeSpan.FromSeconds(7), Isle.Services.ReminderService.NextDelay(Now.AddSeconds(7), Now));
    }
}
