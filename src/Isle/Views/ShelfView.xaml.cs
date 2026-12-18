using System.Linq;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using Isle.Services;

namespace Isle.Views
{
    public partial class ShelfView : UserControl, IIslandView
    {
        private Point _downAt;
        private ShelfItem _downItem;

        public ShelfView()
        {
            InitializeComponent();
            List.ItemsSource = AppHost.Shelf.Items;
            AppHost.Shelf.Items.CollectionChanged += (_, __) => Update();
            Update();
        }

        public void OnShown() => Update();

        private void Update()
        {
            bool any = AppHost.Shelf.Items.Count > 0;
            Empty.Visibility = any ? Visibility.Collapsed : Visibility.Visible;
            Filled.Visibility = any ? Visibility.Visible : Visibility.Collapsed;
        }

        private void OnDragEnter(object s, DragEventArgs e) => Zone.BorderBrush = (System.Windows.Media.Brush)FindResource("Accent");
        private void OnDragLeave(object s, DragEventArgs e) => Zone.SetResourceReference(System.Windows.Controls.Border.BorderBrushProperty, "CardBorder");

        private void OnDrop(object s, DragEventArgs e)
        {
            OnDragLeave(s, e);
            if (e.Data.GetData(DataFormats.FileDrop) is string[] files) AppHost.Shelf.Add(files);
            e.Handled = true;
        }

        private void OnTileDown(object sender, MouseButtonEventArgs e)
        {
            _downItem = null; // нажали на крестик — прошлая плитка не должна «поехать» за мышью
            if (e.OriginalSource is DependencyObject d && FindButton(d)) return;
            _downItem = (sender as FrameworkElement)?.Tag as ShelfItem;
            _downAt = e.GetPosition(this);
            if (e.ClickCount == 2 && _downItem != null)
            {
                OpenItem(_downItem);
                _downItem = null;
            }
        }

        /// <summary>Открывает файл или папку; если их уже переместили или удалили — говорим об этом, а не молчим.</summary>
        private static void OpenItem(ShelfItem item)
        {
            if (!System.IO.File.Exists(item.Path) && !System.IO.Directory.Exists(item.Path))
            {
                ToastBus.Show(new Toast { Kind = ToastKind.Error, Title = "Файл не найден", Subtitle = "Его переместили или удалили. Убери его с полки", Icon = Icons.Info, Important = true, Duration = System.TimeSpan.FromSeconds(3) });
                return;
            }
            SystemControls.Shell(item.Path);
        }

        private void OnMenuOpen(object sender, RoutedEventArgs e)
        {
            if ((sender as FrameworkElement)?.Tag is ShelfItem i) OpenItem(i);
        }

        private void OnMenuShowInFolder(object sender, RoutedEventArgs e)
        {
            if ((sender as FrameworkElement)?.Tag is not ShelfItem i) return;
            if (!System.IO.File.Exists(i.Path) && !System.IO.Directory.Exists(i.Path)) { OpenItem(i); return; }
            try { Isle.Services.SystemControls.Start("explorer.exe", "/select,\"" + i.Path + "\""); }
            catch (System.Exception ex) { Isle.Services.Journal.Warn("shelf", "показать в папке: " + ex.GetType().Name); }
        }

        private void OnTileMove(object sender, MouseEventArgs e)
        {
            if (_downItem == null || e.LeftButton != MouseButtonState.Pressed) return;
            var p = e.GetPosition(this);
            if (System.Math.Abs(p.X - _downAt.X) < 6 && System.Math.Abs(p.Y - _downAt.Y) < 6) return;
            var item = _downItem;
            _downItem = null;
            var data = new DataObject(DataFormats.FileDrop, new[] { item.Path });
            AppHost.Window.SuppressAutoCollapse = true;
            try { DragDrop.DoDragDrop((DependencyObject)sender, data, DragDropEffects.Copy | DragDropEffects.Move | DragDropEffects.Link); }
            finally { AppHost.Window.SuppressAutoCollapse = false; }
            RemoveIfMoved(item);
        }

        /// <summary>Проводник на том же диске не копирует, а перемещает файл (и уже после броска) — пустую плитку убираем с полки.</summary>
        private static async void RemoveIfMoved(ShelfItem item)
        {
            try
            {
                foreach (int ms in new[] { 700, 3000 })
                {
                    await System.Threading.Tasks.Task.Delay(ms);
                    if (!await System.Threading.Tasks.Task.Run(() => IsGone(item.Path))) continue;
                    if (AppHost.Shelf.Items.Contains(item)) AppHost.Shelf.Remove(item);
                    return;
                }
            }
            catch (System.Exception ex) { Journal.Debug("shelf", "проверка после перетаскивания: " + ex.GetType().Name); }
        }

        /// <summary>Файла или папки больше нет, хотя место, где они лежали, доступно (отключённый диск или сеть — не «нет»).</summary>
        public static bool IsGone(string path) =>
            !System.IO.File.Exists(path) && !System.IO.Directory.Exists(path)
            && System.IO.Directory.Exists(System.IO.Path.GetDirectoryName(path.TrimEnd('\\')));

        private static bool FindButton(DependencyObject d)
        {
            while (d != null)
            {
                if (d is Button) return true;
                if (d is Border b && b.Tag is ShelfItem) return false;
                d = System.Windows.Media.VisualTreeHelper.GetParent(d);
            }
            return false;
        }

        private void OnRemove(object sender, RoutedEventArgs e)
        {
            if ((sender as FrameworkElement)?.Tag is ShelfItem i) AppHost.Shelf.Remove(i);
        }

        private void OnClear(object sender, RoutedEventArgs e) => AppHost.Shelf.Clear();
    }
}
