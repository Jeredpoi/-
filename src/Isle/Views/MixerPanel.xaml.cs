using System;
using System.Collections.Generic;
using System.Collections.ObjectModel;
using System.ComponentModel;
using System.Linq;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Threading;
using Isle.Services;

namespace Isle.Views
{
    /// <summary>Строка микшера: одна программа со звуком.</summary>
    public class MixerItem : INotifyPropertyChanged
    {
        public event PropertyChangedEventHandler PropertyChanged;
        private void Raise(string n) => PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(n));

        public string Key { get; init; }
        public string Name { get; set; }
        public ImageSource Icon { get; set; }
        internal AudioService.AppAudioGroup Group { get; set; }
        /// <summary>Ползунок сейчас тянут — опрос не должен перебивать значение.</summary>
        public bool Editing { get; set; }

        private double _vol; private bool _muted; private double _peak; private bool _active = true;
        public double Volume
        {
            get => _vol;
            set { value = Math.Clamp(value, 0, 100); if (Math.Abs(value - _vol) < 0.01) return; _vol = value; Raise(nameof(Volume)); Raise(nameof(VolumeText)); Raise(nameof(MuteIcon)); Apply?.Invoke(this); }
        }
        public bool Muted { get => _muted; set { if (_muted == value) return; _muted = value; Raise(nameof(Muted)); Raise(nameof(MuteIcon)); Raise(nameof(MuteTip)); Raise(nameof(Dim)); } }
        /// <summary>Подсказка у кнопки звука: что произойдёт по нажатию.</summary>
        public string MuteTip => _muted ? "Включить звук" : "Выключить звук";
        public double Peak { get => _peak; set { value = Math.Clamp(value, 0, 1); if (Math.Abs(value - _peak) < 0.005) return; _peak = value; Raise(nameof(Peak)); } }
        public bool Active { get => _active; set { _active = value; Raise(nameof(Dim)); } }
        public string VolumeText => ((int)Math.Round(_vol)).ToString() + "\u00A0%";
        public string MuteIcon => _muted || _vol < 0.5 ? "Mute" : "Volume";
        public double Dim => _muted ? 0.5 : _active ? 1 : 0.7;

        /// <summary>Записать громкость в систему (у тестовых строк не задано).</summary>
        internal Action<MixerItem> Apply { get; set; }
        internal Action<MixerItem> ToggleMute { get; set; }

        /// <summary>Обновить значения из системы, не вызывая запись обратно.</summary>
        internal void Load(double vol, bool muted, bool active)
        {
            var a = Apply; Apply = null;
            if (!Editing) Volume = vol;
            Apply = a;
            Muted = muted; Active = active;
        }
    }

    public partial class MixerPanel : UserControl
    {
        private readonly ObservableCollection<MixerItem> _items = new();
        private readonly DispatcherTimer _poll = new() { Interval = TimeSpan.FromSeconds(1) };
        private readonly DispatcherTimer _meter = new() { Interval = TimeSpan.FromMilliseconds(80) };
        private bool _fake;

        public event Action BackRequested;

        public MixerPanel()
        {
            InitializeComponent();
            List.ItemsSource = _items;
            _poll.Tick += (_, __) => Refresh();
            _meter.Tick += (_, __) => { foreach (var it in _items) if (it.Group != null) it.Peak = it.Group.Peak; };
            _items.CollectionChanged += (_, __) => Empty.Visibility = _items.Count == 0 ? Visibility.Visible : Visibility.Collapsed;
            // Esc из микшера — назад к плееру (как «‹»)
            PreviewKeyDown += (_, e) => { if (e.Key == System.Windows.Input.Key.Escape) { e.Handled = true; BackRequested?.Invoke(); } };
        }

        /// <summary>Опрос идёт только пока панель показана.</summary>
        public void Start()
        {
            if (_fake) return;
            Refresh(); _poll.Start(); _meter.Start();
        }

        public void Stop() { _poll.Stop(); _meter.Stop(); }

        /// <summary>Подставить готовые строки без аудиосистемы (стенд, снимки).</summary>
        public void ShowFake(IEnumerable<MixerItem> items)
        {
            _fake = true; Stop();
            _items.Clear();
            foreach (var i in items) _items.Add(i);
        }

        private void Refresh()
        {
            var groups = AppHost.Audio.AppSessions();
            foreach (var g in groups)
            {
                var it = _items.FirstOrDefault(x => x.Key == g.Key);
                if (it == null)
                {
                    it = new MixerItem
                    {
                        Key = g.Key, Name = g.Name,
                        Icon = g.ExePath != null ? Native.Win32.ShellIcon(g.ExePath) : null,
                        Apply = i => i.Group?.SetVolume((float)(i.Volume / 100.0)),
                        ToggleMute = i => i.Group?.SetMuted(i.Muted)
                    };
                    it.Group = g;
                    it.Load(g.Volume * 100, g.Muted, g.Active);
                    _items.Add(it);
                }
                else { it.Group = g; it.Load(g.Volume * 100, g.Muted, g.Active); }
            }
            for (int i = _items.Count - 1; i >= 0; i--)
                if (!groups.Any(g => g.Key == _items[i].Key)) _items.RemoveAt(i);
        }

        private void OnBack(object s, RoutedEventArgs e) => BackRequested?.Invoke();

        private void OnSliderDown(object s, System.Windows.Input.MouseButtonEventArgs e)
        {
            if ((s as FrameworkElement)?.DataContext is MixerItem it) it.Editing = true;
        }

        private void OnSliderUp(object s, System.Windows.Input.MouseEventArgs e)
        {
            if ((s as FrameworkElement)?.DataContext is not MixerItem it) return;
            it.Editing = false;
            // подняли громкость у выключенной программы — снимаем «выключено», как у общей громкости
            if (it.Muted && it.Volume > 0) { it.Muted = false; it.ToggleMute?.Invoke(it); }
        }

        private void OnMuteClick(object s, RoutedEventArgs e)
        {
            if ((s as FrameworkElement)?.DataContext is not MixerItem it) return;
            it.Muted = !it.Muted;
            it.ToggleMute?.Invoke(it);
        }
    }
}
