using System;
using System.Windows;
using System.Windows.Threading;

namespace Isle.Views
{
    /// <summary>
    /// Отсчёт до Нового года на «Главной»: пилюля в строке ярлыков, видна с 1 декабря. Тикает раз в секунду,
    /// и только пока «Главная» на экране. В последний день — «Сегодня!», 1 января — «С Новым годом!».
    /// </summary>
    public partial class HomeView
    {
        private DispatcherTimer _nyTimer;

        /// <summary>Что показать в момент now: видна ли пилюля, крупная часть (дни) и мелкая (часы:минуты:секунды).</summary>
        public static (bool Show, string Main, string Clock) NewYearText(DateTime now)
        {
            if (now.Month == 1 && now.Day == 1) return (true, "С Новым годом!", "");
            if (now.Month != 12) return (false, "", "");
            var left = new DateTime(now.Year + 1, 1, 1) - now;
            if (left <= TimeSpan.Zero) return (true, "С Новым годом!", "");
            string clock = left.Hours.ToString("00") + ":" + left.Minutes.ToString("00") + ":" + left.Seconds.ToString("00");
            int days = left.Days;
            return days == 0 ? (true, "Сегодня!", clock) : (true, days + " " + DaysWord(days), clock);
        }

        /// <summary>1 день, 2 дня, 5 дней, 11 дней, 21 день, 24 дня.</summary>
        public static string DaysWord(int n)
        {
            int m100 = n % 100, m10 = n % 10;
            if (m100 is >= 11 and <= 14) return "дней";
            return m10 == 1 ? "день" : m10 is >= 2 and <= 4 ? "дня" : "дней";
        }

        private void InitNewYear()
        {
            _nyTimer = new DispatcherTimer(DispatcherPriority.Background) { Interval = TimeSpan.FromSeconds(1) };
            _nyTimer.Tick += (_, __) => UpdateNewYear();
            IsVisibleChanged += (_, __) =>
            {
                if (IsVisible) { UpdateNewYear(); _nyTimer.Start(); }
                else _nyTimer.Stop();
            };
            UpdateNewYear();
        }

        private void UpdateNewYear()
        {
            var (show, main, clock) = NewYearText(DateTime.Now);
            NewYearPill.Visibility = show ? Visibility.Visible : Visibility.Collapsed;
            if (!show) { _nyTimer?.Stop(); return; }
            if (NewYearDays.Text != main) NewYearDays.Text = main;
            if (NewYearTime.Text != clock) NewYearTime.Text = clock;
            NewYearTime.Visibility = clock.Length > 0 ? Visibility.Visible : Visibility.Collapsed;
        }
    }
}
