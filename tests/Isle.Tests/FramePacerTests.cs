using System;
using Isle.Helpers;
using Xunit;

namespace Isle.Tests
{
    public class FramePacerTests
    {
        [Theory]
        [InlineData(144, 60, 600)]
        [InlineData(144, 120, 1200)]
        [InlineData(60, 60, 600)]
        [InlineData(60, 120, 600)]
        [InlineData(144, 0, 1440)]
        public void DeliversExpectedCadenceAcrossTenSeconds(int refresh, int cap, int expected)
        {
            var pacer = new FramePacer();
            int count = 0;
            double elapsed = 0;
            for (int i = 0; i <= refresh * 10; i++)
            {
                double time = Math.Round(1000d * i / refresh) / 1000;
                if (pacer.TryStep(time, cap, out var dt))
                {
                    count++;
                    elapsed += dt;
                }
                Assert.False(pacer.TryStep(time, cap, out _));
            }
            Assert.Equal(expected, count);
            Assert.Equal(10d, elapsed, 6);
        }

        [Fact]
        public void SkipsMissedDeadlinesAndAppliesChangedLimit()
        {
            var pacer = new FramePacer();
            Assert.False(pacer.TryStep(0, 60, out _));
            Assert.True(pacer.TryStep(3, 60, out var elapsed));
            Assert.Equal(3d, elapsed);
            Assert.False(pacer.TryStep(3.005, 60, out _));
            Assert.True(pacer.TryStep(3.006, 0, out _));
            Assert.False(pacer.TryStep(3.012, 30, out _));
            Assert.True(pacer.TryStep(3.04, 30, out _));
        }
    }
}
