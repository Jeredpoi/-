using System;
using System.IO;
using System.Linq;
using System.Text.RegularExpressions;

namespace Isle.Services
{
    /// <summary>
    /// Куда ведёт уведомление: путь к файлу или папке из его текста («Запись сохранена: C:\…\видео.mkv»),
    /// а у OBS без пути — папка записей из его настроек (иначе «Видео») и свежий файл в ней.
    /// Клик по такой плашке и кнопка-папка открывают это место (файл — выделенным в проводнике). Пути в журнал не пишутся.
    /// </summary>
    internal static class NotificationPaths
    {
        private static readonly Regex PathRx = new(@"[A-Za-z]:\\[^\r\n<>""|?*]+", RegexOptions.Compiled);

        public static (string File, string Folder) Find(string title, string body, string app, string appId)
        {
            try
            {
                string text = (title ?? "") + "\n" + (body ?? "");
                foreach (Match m in PathRx.Matches(text))
                {
                    // путь бывает с пробелами и с текстом после него: укорачиваем с конца по пробелам, пока не найдётся
                    string s = m.Value.TrimEnd();
                    for (int tries = 0; tries < 10 && s.Length > 3; tries++)
                    {
                        string p = s.TrimEnd('.', ',', ';', ')', '»', '"', '\'', ' ');
                        if (File.Exists(p)) return (p, Path.GetDirectoryName(p));
                        if (Directory.Exists(p)) return (null, p);
                        int sp = s.LastIndexOf(' ');
                        if (sp < 3) break;
                        s = s.Substring(0, sp);
                    }
                }
                if (IsObs(app, appId) && IsObsOutput(text))
                {
                    var folder = ObsOutputFolder();
                    if (folder != null && Directory.Exists(folder))
                    {
                        // самый свежий файл — тот, о котором уведомление (появился только что)
                        var fresh = new DirectoryInfo(folder).EnumerateFiles().Where(f => DateTime.Now - f.LastWriteTime < TimeSpan.FromMinutes(3))
                                                             .OrderByDescending(f => f.LastWriteTime).FirstOrDefault();
                        return (fresh?.FullName, folder);
                    }
                }
            }
            catch { }
            return (null, null);
        }

        private static bool IsObs(string app, string appId) =>
            (app ?? "").Contains("OBS", StringComparison.OrdinalIgnoreCase) || (appId ?? "").Contains("obs", StringComparison.OrdinalIgnoreCase);

        private static bool IsObsOutput(string text)
        {
            string t = text.ToLowerInvariant();
            return t.Contains("запис") || t.Contains("record") || t.Contains("повтор") || t.Contains("replay") || t.Contains("скриншот") || t.Contains("screenshot") || t.Contains("сохран") || t.Contains("saved");
        }

        /// <summary>Папка записей OBS из текущего профиля (простой или расширенный режим вывода); иначе «Видео».</summary>
        private static string ObsOutputFolder()
        {
            string videos = Environment.GetFolderPath(Environment.SpecialFolder.MyVideos);
            try
            {
                string root = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), "obs-studio");
                string global = Path.Combine(root, "global.ini"), user = Path.Combine(root, "user.ini");
                string profileDir = Ini(File.Exists(user) ? user : global, "Basic", "ProfileDir") ?? Ini(global, "Basic", "ProfileDir");
                if (string.IsNullOrEmpty(profileDir)) return videos;
                string basic = Path.Combine(root, "basic", "profiles", profileDir, "basic.ini");
                if (!File.Exists(basic)) return videos;
                string mode = Ini(basic, "Output", "Mode") ?? "Simple";
                string path = mode.Equals("Advanced", StringComparison.OrdinalIgnoreCase)
                    ? Ini(basic, "AdvOut", "RecFilePath") ?? Ini(basic, "AdvOut", "FFFilePath")
                    : Ini(basic, "SimpleOutput", "FilePath");
                return string.IsNullOrWhiteSpace(path) ? videos : path.Replace('/', '\\');
            }
            catch { return videos; }
        }

        private static string Ini(string file, string section, string key)
        {
            if (!File.Exists(file)) return null;
            bool inSection = false;
            foreach (var raw in File.ReadLines(file))
            {
                var line = raw.Trim();
                if (line.StartsWith("[")) { inSection = line.Equals("[" + section + "]", StringComparison.OrdinalIgnoreCase); continue; }
                if (!inSection) continue;
                int eq = line.IndexOf('=');
                if (eq > 0 && line.Substring(0, eq).Trim().Equals(key, StringComparison.OrdinalIgnoreCase)) return line.Substring(eq + 1).Trim();
            }
            return null;
        }
    }
}
