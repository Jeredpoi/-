using System;
using System.Diagnostics;
using System.Threading.Tasks;
using Isle.Native;

namespace Isle.Services
{
    /// <summary>
    /// Клик по уведомлению Telegram Desktop → открыть чат отправителя.
    /// Windows не отдаёт ни аргумент запуска тоста, ни id чата, есть только заголовок (имя чата). tg://-ссылки без
    /// username/телефона не работают, поэтому: окно Telegram на передний план → Esc → Ctrl+F (поиск) → имя → Enter
    /// (Telegram открывает первый найденный чат). Любая неудача — остаётся просто открытый Telegram.
    /// В журнал имя чата не пишем — только технические данные.
    /// </summary>
    internal static class TelegramChat
    {
        public static bool IsTelegramDesktop(string appId) =>
            appId != null && appId.Contains("Telegram", StringComparison.OrdinalIgnoreCase)
            && !appId.Contains("Phone", StringComparison.OrdinalIgnoreCase);

        /// <summary>Имя чата из заголовка: «Отправитель @ Группа» → «Группа»; пусто, если заголовок не про чат.</summary>
        public static string ChatName(string title)
        {
            title = title?.Trim();
            if (string.IsNullOrEmpty(title)) return null;
            int at = title.LastIndexOf(" @ ", StringComparison.Ordinal);
            if (at >= 0) title = title.Substring(at + 3).Trim();
            if (title.Length == 0 || title.Equals("Telegram", StringComparison.OrdinalIgnoreCase)) return null;
            return title.Length > 64 ? title.Substring(0, 64) : title;
        }

        private static bool TelegramInForeground()
        {
            try
            {
                var fg = Win32.GetForegroundWindow();
                if (fg == IntPtr.Zero) return false;
                Win32.GetWindowThreadProcessId(fg, out var pid);
                using var p = Process.GetProcessById((int)pid);
                return p.ProcessName.Equals("Telegram", StringComparison.OrdinalIgnoreCase);
            }
            catch { return false; }
        }

        public static void OpenChatAsync(string chat)
        {
            _ = Task.Run(async () =>
            {
                try
                {
                    // ждём, пока окно Telegram станет активным (оно могло быть свёрнуто или только запускаться)
                    bool ready = false;
                    for (int i = 0; i < 40 && !(ready = TelegramInForeground()); i++) await Task.Delay(100);
                    if (!ready) { Journal.Debug("notify", "Telegram: окно не стало активным — чат не открыт"); return; }
                    await Task.Delay(350); // дать окну отрисоваться и принять ввод
                    if (!TelegramInForeground()) return;
                    Win32.SendKeyCombo(0x1B);                 // Esc — закрыть открытый чат/поиск
                    await Task.Delay(150);
                    if (!TelegramInForeground()) return;
                    Win32.SendKeyCombo(0x11, 0x46);           // Ctrl+F — поиск по чатам
                    await Task.Delay(200);
                    if (!TelegramInForeground()) return;
                    Win32.TypeUnicode(chat);
                    await Task.Delay(700);                    // результаты поиска приходят не мгновенно
                    if (!TelegramInForeground()) return;
                    Win32.SendKeyCombo(0x0D);                 // Enter — первый результат
                    Journal.Debug("notify", "Telegram: чат открыт поиском");
                }
                catch (Exception ex) { Journal.Debug("notify", "Telegram: не удалось открыть чат: " + ex.Message); }
            });
        }
    }
}
