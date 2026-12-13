using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Text;
using Isle.Native;

namespace Isle.Services
{
    /// <summary>
    /// Впереди игра? Полноэкранного окна мало: так же выглядят видео в браузере, просмотр фото в Telegram и показ экрана.
    /// Смотрим на приметы игр: список Windows (Xbox Game Bar запоминает запущенные игры), папки Steam, Epic и других
    /// магазинов, окна известных движков. Никаких обращений внутрь процесса игры — античиту не на что ругаться.
    /// </summary>
    public static class GameDetector
    {
        /// <summary>Точно не игры, даже если Windows записала их в «игры» или они лежат в папке Steam.</summary>
        private static readonly HashSet<string> NotGames = new(StringComparer.OrdinalIgnoreCase)
        {
            "chrome", "msedge", "firefox", "opera", "opera_gx", "brave", "vivaldi", "browser", "yandex", "zen", "arc",
            "telegram", "discord", "slack", "whatsapp", "zoom", "teams", "ms-teams", "spotify",
            "vlc", "mpc-hc64", "mpc-hc", "mpc-be64", "potplayermini64", "potplayer", "mpv", "wmplayer", "microsoft.media.player", "video.ui",
            "powerpnt", "winword", "excel", "acrobat", "code", "devenv", "rider64", "blender", "photoshop", "krita", "aseprite",
            "obs64", "obs32", "streamlabs obs", "steam", "steamwebhelper", "epicgameslauncher", "losslessscaling", "robloxstudiobeta",
            "wallpaper32", "wallpaper64", "wallpaperengine", "ui32", "soundpad", "driverbooster", "fences", "explorer", "isle",
        };

        private static readonly string[] GameFolders =
        {
            @"\steamapps\common\", @"\epic games\", @"\riot games\", @"\rockstar games\", @"\gog galaxy\games\", @"\gog games\",
            @"\ubisoft game launcher\games\", @"\ea games\", @"\origin games\", @"\xboxgames\", @"\battlestate games\", @"\roblox\versions\",
        };

        /// <summary>Окна игровых движков; в обычном (не полноэкранном) окне такой класс бывает и у программ — поэтому только на весь экран.</summary>
        private static readonly string[] EngineClasses = { "UnityWndClass", "UnrealWindow", "SDL_app", "Valve001", "GLFW30", "LWJGL", "CryENGINE" };

        private static HashSet<string> _known = new(StringComparer.OrdinalIgnoreCase);
        private static long _knownAt;

        /// <summary>Игра ли это окно. fullscreen — оно занимает весь экран.</summary>
        /// <param name="load">Показывать ли нагрузку. Выключенная в списке игра остаётся игрой (остров рисует процессор), но без нагрузки.</param>
        public static bool IsGame(IntPtr window, bool fullscreen, out bool load)
        {
            load = false;
            if (window == IntPtr.Zero) return false;
            // путь читаем каждый раз (это микросекунды, зовут раз в несколько секунд): и окно, и номер процесса Windows отдаёт повторно,
            // и запомненный путь мог бы оказаться от уже закрытой программы
            Win32.GetWindowThreadProcessId(window, out uint pid);
            string path = PathOf(pid);
            string process = path.Length > 0 ? GameLibrary.ProcessNameOf(path) : NameOf(pid); // путь могут не отдать (античит, права)
            var cls = new StringBuilder(128);
            Win32.GetClassName(window, cls, cls.Capacity);
            bool exclusive = fullscreen && Win32.SHQueryUserNotificationState(out int state) == 0 && state == 3; // QUNS_RUNNING_D3D_FULL_SCREEN
            bool known = KnownToWindows(path);
            load = Decide(GameLibrary.Snapshot, path, process, cls.ToString(), fullscreen, exclusive, known);
            return load || Classify(path, cls.ToString(), fullscreen, exclusive, known);
        }

        internal static bool IsNotGame(string process) => NotGames.Contains(process ?? "");

        /// <summary>Показывать ли нагрузку. Сначала слово пользователя (выключил, добавил сам), потом найденное в магазинах, потом приметы.</summary>
        internal static bool Decide(GameSnapshot games, string path, string process, string windowClass, bool fullscreen, bool exclusive, bool knownToWindows)
        {
            switch (games.Find(path, process))
            {
                case GameVerdict.Disabled: return false;
                case GameVerdict.Manual: return true;
                case GameVerdict.Found when !IsNotGame(process): return true; // в папке игры бывает и браузер, и плеер
            }
            if (string.IsNullOrEmpty(path) && IsNotGame(process)) return false;
            return Classify(path, windowClass, fullscreen, exclusive, knownToWindows);
        }

        internal static bool Classify(string path, string windowClass, bool fullscreen, bool exclusive, bool knownToWindows)
        {
            path ??= "";
            string name = path.Length == 0 ? "" : Path.GetFileNameWithoutExtension(path);
            if (NotGames.Contains(name)) return false;
            if (exclusive || knownToWindows) return true;
            if (GameFolders.Any(f => path.Contains(f, StringComparison.OrdinalIgnoreCase))) return true;
            return fullscreen && EngineClasses.Any(c => (windowClass ?? "").StartsWith(c, StringComparison.OrdinalIgnoreCase));
        }

        /// <summary>Игры, которые узнала сама Windows (Game Bar). Список перечитываем не чаще раза в минуту.</summary>
        private static bool KnownToWindows(string path)
        {
            if (string.IsNullOrEmpty(path)) return false;
            if (_known.Contains(path)) return true;
            long now = Environment.TickCount64;
            if (_knownAt != 0 && now - _knownAt < 60_000) return false;
            _knownAt = now;
            try
            {
                var set = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
                using var root = Microsoft.Win32.Registry.CurrentUser.OpenSubKey(@"System\GameConfigStore\Children");
                if (root != null)
                    foreach (var id in root.GetSubKeyNames())
                    {
                        using var k = root.OpenSubKey(id);
                        if (k?.GetValue("MatchedExeFullPath") is string exe && exe.Length > 0) set.Add(exe);
                    }
                _known = set;
            }
            catch { }
            return _known.Contains(path);
        }

        /// <summary>Имя процесса без .exe; работает и там, где путь не отдают.</summary>
        internal static string NameOf(uint pid)
        {
            try { using var p = System.Diagnostics.Process.GetProcessById((int)pid); return p.ProcessName; }
            catch { return ""; }
        }

        internal static string PathOf(uint pid)
        {
            var h = OpenProcess(0x1000 /* PROCESS_QUERY_LIMITED_INFORMATION */, false, pid);
            if (h == IntPtr.Zero) return "";
            try
            {
                var sb = new StringBuilder(1024);
                int n = sb.Capacity;
                return QueryFullProcessImageName(h, 0, sb, ref n) ? sb.ToString() : "";
            }
            finally { CloseHandle(h); }
        }

        [DllImport("kernel32.dll")] private static extern IntPtr OpenProcess(uint access, bool inherit, uint pid);
        [DllImport("kernel32.dll")] private static extern bool CloseHandle(IntPtr h);
        [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] private static extern bool QueryFullProcessImageName(IntPtr h, int flags, StringBuilder name, ref int size);
    }
}
