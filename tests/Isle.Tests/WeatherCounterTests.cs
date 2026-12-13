using System;
using Isle.Services;
using Isle.Views;
using Xunit;

namespace Isle.Tests
{
    /// <summary>«Погода»: числа идут от показанного к новому и никогда не обнуляются.</summary>
    public class WeatherCounterTests
    {
        private static readonly Func<double, string> Deg = v => WeatherService.Deg(v) + "°";

        [Fact]
        public void StartsFromShownValue() => Assert.Equal(-5, WeatherView.CountFrom(-5, 12, true, Deg));

        [Fact]
        public void NoPreviousDataShowsTargetAtOnce() => Assert.Equal(-5, WeatherView.CountFrom(null, -5, true, Deg));

        [Fact]
        public void HiddenTabShowsTargetAtOnce() => Assert.Equal(12, WeatherView.CountFrom(-5, 12, false, Deg));

        [Fact]
        public void SameTextStands() => Assert.Equal(-5.2, WeatherView.CountFrom(-5, -5.2, true, Deg)); // на экране и так −5°

        [Fact]
        public void GoesSmoothlyWithoutOvershootOrJump()
        {
            Assert.Equal(-5, WeatherView.CountAt(-5, 12, 0));
            Assert.Equal(12, WeatherView.CountAt(-5, 12, 500));
            double prev = -5;
            for (int ms = 0; ms <= 500; ms += 16)
            {
                double v = WeatherView.CountAt(-5, 12, ms);
                Assert.InRange(v, prev, 12);
                prev = v;
            }
            // обновилось посреди перехода — новый отсчёт продолжает с промежуточного числа
            double mid = WeatherView.CountAt(-5, 12, 150);
            Assert.Equal(mid, WeatherView.CountAt(WeatherView.CountFrom(mid, 3, true, Deg), 3, 0));
        }
    }
}
