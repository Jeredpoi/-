using System;
using System.Collections.Generic;
using System.Linq;
using System.Runtime.InteropServices;
using System.Windows.Threading;
using NAudio.CoreAudioApi;
using NAudio.CoreAudioApi.Interfaces;

namespace Isle.Services
{
    public class AudioDevice
    {
        public string Id { get; set; }
        public string Name { get; set; }
        public override string ToString() => Name;
    }

    /// <summary>Громкость, устройство вывода и уровень звука (для «живых» полосок).</summary>
    public class AudioService : IMMNotificationClient, IDisposable
    {
        private readonly MMDeviceEnumerator _enum = new();
        private MMDevice _device;
        private readonly Dispatcher _ui;
        private bool _suppress;

        public event Action<float, bool> VolumeChanged;
        public event Action DeviceChanged;

        public AudioService(Dispatcher ui)
        {
            _ui = ui;
            try { _enum.RegisterEndpointNotificationCallback(this); } catch { }
            Bind();
        }

        private void Bind()
        {
            try
            {
                if (_device != null)
                {
                    try { _device.AudioEndpointVolume.OnVolumeNotification -= OnVol; } catch { }
                    _device.Dispose();
                }
                _device = _enum.GetDefaultAudioEndpoint(DataFlow.Render, Role.Multimedia);
                _device.AudioEndpointVolume.OnVolumeNotification += OnVol;
            }
            catch { _device = null; }
        }

        private void OnVol(AudioVolumeNotificationData d)
        {
            if (_suppress) return;
            _ui.InvokeAsync(() => VolumeChanged?.Invoke(d.MasterVolume, d.Muted));
        }

        public float Volume
        {
            get { try { return _device?.AudioEndpointVolume.MasterVolumeLevelScalar ?? 0; } catch { return 0; } }
            set
            {
                try
                {
                    if (_device == null) return;
                    _suppress = true;
                    _device.AudioEndpointVolume.MasterVolumeLevelScalar = Math.Clamp(value, 0f, 1f);
                }
                catch { }
                finally { _suppress = false; }
            }
        }

        // ---------- Громкость отдельного приложения (как в «Микшере громкости» Windows) ----------

        /// <summary>
        /// Звуковые сессии плеера, который сейчас играет. AUMID у плееров разный: «Spotify.exe»,
        /// «SpotifyAB.SpotifyMusic_…!Spotify», «Chrome», «MSEdge», у Firefox — хэш. Сопоставляем с именем процесса.
        /// </summary>
        private static List<AudioSessionControl> SessionsFor(string appId, MMDevice device)
        {
            var result = new List<AudioSessionControl>();
            if (device == null || string.IsNullOrWhiteSpace(appId)) return result;
            var id = appId.ToLowerInvariant();
            string want = id.Contains("spotify") ? "spotify"
                : id.Contains("msedge") ? "msedge"
                : id.Contains("chrome") ? "chrome"
                : id == "308046b0af4a39cb" || id.Contains("firefox") ? "firefox"
                : id.Contains("yandex") ? "yandex"
                : System.IO.Path.GetFileNameWithoutExtension(id.Split('!')[0].Split('_')[0].Split('\\').Last());
            try
            {
                var mgr = device.AudioSessionManager;
                mgr.RefreshSessions();
                var sessions = mgr.Sessions;
                for (int i = 0; i < sessions.Count; i++)
                {
                    var ses = sessions[i];
                    if (ses.IsSystemSoundsSession) continue;
                    string name;
                    try { using var p = System.Diagnostics.Process.GetProcessById((int)ses.GetProcessID); name = p.ProcessName.ToLowerInvariant(); }
                    catch { continue; }
                    if (want.Length > 0 && (name.Contains(want) || want.Contains(name))) result.Add(ses);
                }
            }
            catch { }
            return result;
        }

        /// <summary>Громкость плеера 0..1 (как стоит в самом приложении / микшере Windows); null — плеер не найден.</summary>
        public float? AppVolume(string appId) => ReadAppVolume(appId, _device);

        /// <summary>
        /// То же в фоне: перебор звуковых сессий занимал до 200 мс и задерживал раскрытие острова.
        /// Объекты звука Windows привязаны к своему потоку, поэтому устройство здесь открываем отдельное.
        /// </summary>
        public static System.Threading.Tasks.Task<float?> AppVolumeAsync(string appId) => System.Threading.Tasks.Task.Run(() =>
        {
            try
            {
                using var en = new MMDeviceEnumerator();
                using var dev = en.GetDefaultAudioEndpoint(DataFlow.Render, Role.Multimedia);
                return ReadAppVolume(appId, dev);
            }
            catch { return (float?)null; }
        });

        private static float? ReadAppVolume(string appId, MMDevice device)
        {
            try
            {
                var list = SessionsFor(appId, device);
                if (list.Count == 0) return null;
                // у плеера бывает несколько сессий (старые, тихие) — берём ту, что сейчас звучит
                var playing = list.Where(x => x.State == NAudio.CoreAudioApi.Interfaces.AudioSessionState.AudioSessionStateActive).ToList();
                var pick = (playing.Count > 0 ? playing : list).OrderByDescending(x => { try { return x.AudioMeterInformation.MasterPeakValue; } catch { return 0f; } }).First();
                return pick.SimpleAudioVolume.Volume;
            }
            catch { return null; }
        }

        /// <summary>false — звуковых сессий плеера пока нет (он ещё не начал выводить звук).</summary>
        public bool SetAppVolume(string appId, float v)
        {
            try
            {
                var list = SessionsFor(appId, _device);
                foreach (var ses in list) ses.SimpleAudioVolume.Volume = Math.Clamp(v, 0f, 1f);
                return list.Count > 0;
            }
            catch { return false; }
        }

        // ---------- Микшер: все приложения, которые сейчас выводят звук ----------

        [DllImport("kernel32.dll")] private static extern IntPtr OpenProcess(uint access, bool inherit, int pid);
        [DllImport("kernel32.dll")] private static extern bool CloseHandle(IntPtr h);
        [DllImport("kernel32.dll", CharSet = CharSet.Unicode)]
        private static extern bool QueryFullProcessImageName(IntPtr h, int flags, System.Text.StringBuilder name, ref int size);

        private static readonly Dictionary<string, string> NameCache = new(StringComparer.OrdinalIgnoreCase);
        private static readonly HashSet<string> Browsers = new(StringComparer.OrdinalIgnoreCase)
            { "chrome", "msedge", "firefox", "opera", "opera_gx", "brave", "vivaldi", "yandex", "browser" };

        private static string PathOfProcess(int pid)
        {
            var h = OpenProcess(0x1000, false, pid); // PROCESS_QUERY_LIMITED_INFORMATION — хватает и для чужих процессов
            if (h == IntPtr.Zero) return null;
            try
            {
                var sb = new System.Text.StringBuilder(1024);
                int n = sb.Capacity;
                return QueryFullProcessImageName(h, 0, sb, ref n) ? sb.ToString() : null;
            }
            finally { CloseHandle(h); }
        }

        /// <summary>Понятное имя программы: «Браузер» для браузеров, иначе описание из свойств exe, иначе имя файла.</summary>
        private static string FriendlyName(string exe)
        {
            var file = System.IO.Path.GetFileNameWithoutExtension(exe);
            if (Browsers.Contains(file)) return "Браузер";
            if (NameCache.TryGetValue(exe, out var c)) return c;
            string name = null;
            try { name = System.Diagnostics.FileVersionInfo.GetVersionInfo(exe).FileDescription?.Trim(); } catch { }
            if (string.IsNullOrEmpty(name)) name = file;
            return NameCache[exe] = name;
        }

        /// <summary>Все звуковые сессии одной программы (у браузера их несколько) — для микшера.</summary>
        public class AppAudioGroup
        {
            public string Key { get; init; }
            public string Name { get; init; }
            public string ExePath { get; init; }
            public bool IsSystem { get; init; }
            public bool Active { get; set; }
            internal List<AudioSessionControl> Sessions { get; } = new();

            public float Volume { get { try { return Sessions.Count == 0 ? 0 : Sessions.Max(x => x.SimpleAudioVolume.Volume); } catch { return 0; } } }
            public bool Muted { get { try { return Sessions.Count > 0 && Sessions.All(x => x.SimpleAudioVolume.Mute); } catch { return false; } } }
            public float Peak { get { try { return Sessions.Count == 0 ? 0 : Sessions.Max(x => x.AudioMeterInformation.MasterPeakValue); } catch { return 0; } } }
            public void SetVolume(float v) { foreach (var s in Sessions) try { s.SimpleAudioVolume.Volume = Math.Clamp(v, 0f, 1f); } catch { } }
            public void SetMuted(bool m) { foreach (var s in Sessions) try { s.SimpleAudioVolume.Mute = m; } catch { } }
        }

        /// <summary>Программы со звуковыми сессиями на текущем устройстве: играющие выше, «Системные звуки» — в конце.</summary>
        /// <summary>Путь exe по PID, уже известные PID не опрашиваются заново (раз в секунду это были бы открытия всех процессов).</summary>
        private readonly Dictionary<int, string> _pidExe = new();

        public List<AppAudioGroup> AppSessions()
        {
            var groups = new Dictionary<string, AppAudioGroup>();
            if (_device == null) return new List<AppAudioGroup>();
            var seenPids = new HashSet<int>();
            try
            {
                var mgr = _device.AudioSessionManager;
                mgr.RefreshSessions();
                var sessions = mgr.Sessions;
                int me = Environment.ProcessId;
                for (int i = 0; i < sessions.Count; i++)
                {
                    var ses = sessions[i];
                    try
                    {
                        if (ses.State == AudioSessionState.AudioSessionStateExpired) continue;
                        AppAudioGroup g;
                        if (ses.IsSystemSoundsSession)
                        {
                            if (!groups.TryGetValue("system", out g)) groups["system"] = g = new AppAudioGroup { Key = "system", Name = "Системные звуки", IsSystem = true };
                        }
                        else
                        {
                            int pid = (int)ses.GetProcessID;
                            if (pid == me || pid == 0) continue;
                            seenPids.Add(pid);
                            if (!_pidExe.TryGetValue(pid, out var exe))
                            {
                                exe = PathOfProcess(pid);
                                if (exe == null) { try { using var p = System.Diagnostics.Process.GetProcessById(pid); exe = p.ProcessName + ".exe"; } catch { continue; } }
                                _pidExe[pid] = exe;
                            }
                            var key = System.IO.Path.GetFileNameWithoutExtension(exe).ToLowerInvariant();
                            if (!groups.TryGetValue(key, out g)) groups[key] = g = new AppAudioGroup { Key = key, Name = FriendlyName(exe), ExePath = exe };
                        }
                        g.Sessions.Add(ses);
                        if (ses.State == AudioSessionState.AudioSessionStateActive) g.Active = true;
                    }
                    catch { }
                }
                // забываем PID, которых уже нет в списке сессий (процесс закрылся и номер могли занять другие)
                if (_pidExe.Count > seenPids.Count)
                {
                    var stale = new List<int>();
                    foreach (var k in _pidExe.Keys) if (!seenPids.Contains(k)) stale.Add(k);
                    foreach (var k in stale) _pidExe.Remove(k);
                }
            }
            catch { }
            return groups.Values.OrderBy(g => g.IsSystem).ThenByDescending(g => g.Active).ThenBy(g => g.Name, StringComparer.CurrentCultureIgnoreCase).ToList();
        }

        public bool Muted
        {
            get { try { return _device?.AudioEndpointVolume.Mute ?? false; } catch { return false; } }
            set { try { if (_device != null) _device.AudioEndpointVolume.Mute = value; } catch { } }
        }

        /// <summary>Микрофон по умолчанию: выключен ли.</summary>
        public bool MicMuted
        {
            get
            {
                try { using var d = _enum.GetDefaultAudioEndpoint(DataFlow.Capture, Role.Communications); return d.AudioEndpointVolume.Mute; }
                catch { return false; }
            }
            set
            {
                try { using var d = _enum.GetDefaultAudioEndpoint(DataFlow.Capture, Role.Communications); d.AudioEndpointVolume.Mute = value; }
                catch { }
            }
        }

        // Пик читают за кадр несколько мест (полоски, Клоди, гирлянда) — каждое чтение это вызов COM; в пределах ~одного кадра отдаём прежнее
        private float _peakCached; private long _peakAt;
        public float Peak
        {
            get
            {
                long now = System.Diagnostics.Stopwatch.GetTimestamp();
                if (now - _peakAt < System.Diagnostics.Stopwatch.Frequency / 90) return _peakCached;
                _peakAt = now;
                try { return _peakCached = _device?.AudioMeterInformation.MasterPeakValue ?? 0; } catch { return _peakCached = 0; }
            }
        }

        public string DeviceName
        {
            get { try { return _device?.FriendlyName ?? "Нет устройства"; } catch { return ""; } }
        }

        public string DeviceId
        {
            get { try { return _device?.ID; } catch { return null; } }
        }

        public List<AudioDevice> OutputDevices()
        {
            var list = new List<AudioDevice>();
            try
            {
                foreach (var d in _enum.EnumerateAudioEndPoints(DataFlow.Render, DeviceState.Active))
                {
                    list.Add(new AudioDevice { Id = d.ID, Name = d.FriendlyName });
                    d.Dispose();
                }
            }
            catch { }
            return list;
        }

        public void SetDefault(string id)
        {
            try
            {
                var cfg = (IPolicyConfig)new PolicyConfigClient();
                cfg.SetDefaultEndpoint(id, ERole.eConsole);
                cfg.SetDefaultEndpoint(id, ERole.eMultimedia);
                cfg.SetDefaultEndpoint(id, ERole.eCommunications);
            }
            catch { }
        }

        // IMMNotificationClient
        public void OnDeviceStateChanged(string deviceId, DeviceState newState) { }
        public void OnDeviceAdded(string pwstrDeviceId) { }
        public void OnDeviceRemoved(string deviceId) { }
        public void OnPropertyValueChanged(string pwstrDeviceId, PropertyKey key) { }
        public void OnDefaultDeviceChanged(DataFlow flow, Role role, string defaultDeviceId)
        {
            if (flow != DataFlow.Render || role != Role.Multimedia) return;
            _ui.InvokeAsync(() => { Bind(); DeviceChanged?.Invoke(); });
        }

        public void Dispose()
        {
            try { _enum.UnregisterEndpointNotificationCallback(this); } catch { }
            _device?.Dispose();
            _enum.Dispose();
        }

        // Недокументированный, но давно стабильный интерфейс Windows для смены устройства по умолчанию.
        private enum ERole { eConsole = 0, eMultimedia = 1, eCommunications = 2 }

        [ComImport, Guid("870af99c-171d-4f9e-af0d-e63df40c2bc9")]
        private class PolicyConfigClient { }

        [ComImport, Guid("f8679f50-850a-41cf-9c72-430f290290c8"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
        private interface IPolicyConfig
        {
            [PreserveSig] int GetMixFormat([MarshalAs(UnmanagedType.LPWStr)] string id, IntPtr fmt);
            [PreserveSig] int GetDeviceFormat([MarshalAs(UnmanagedType.LPWStr)] string id, bool def, IntPtr fmt);
            [PreserveSig] int ResetDeviceFormat([MarshalAs(UnmanagedType.LPWStr)] string id);
            [PreserveSig] int SetDeviceFormat([MarshalAs(UnmanagedType.LPWStr)] string id, IntPtr a, IntPtr b);
            [PreserveSig] int GetProcessingPeriod([MarshalAs(UnmanagedType.LPWStr)] string id, bool def, IntPtr a, IntPtr b);
            [PreserveSig] int SetProcessingPeriod([MarshalAs(UnmanagedType.LPWStr)] string id, IntPtr a);
            [PreserveSig] int GetShareMode([MarshalAs(UnmanagedType.LPWStr)] string id, IntPtr mode);
            [PreserveSig] int SetShareMode([MarshalAs(UnmanagedType.LPWStr)] string id, IntPtr mode);
            [PreserveSig] int GetPropertyValue([MarshalAs(UnmanagedType.LPWStr)] string id, IntPtr key, IntPtr value);
            [PreserveSig] int SetPropertyValue([MarshalAs(UnmanagedType.LPWStr)] string id, IntPtr key, IntPtr value);
            [PreserveSig] int SetDefaultEndpoint([MarshalAs(UnmanagedType.LPWStr)] string id, ERole role);
            [PreserveSig] int SetEndpointVisibility([MarshalAs(UnmanagedType.LPWStr)] string id, bool visible);
        }
    }
}
