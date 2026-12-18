using System;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;

namespace Isle.Helpers
{
    /// <summary>
    /// Значки типов файлов: «лист с загнутым уголком» в цвете типа + подпись или фигура.
    /// Рисунки свои, векторные (DrawingImage 40×40, заморожен, годится из любого потока); кеш по расширению.
    /// Для картинок после завершения загрузки есть миниатюра самого файла (<see cref="LoadThumbAsync"/>).
    /// </summary>
    public static class FileBadge
    {
        private enum Kind { Text, Zip, Note, Play, Generic }
        private sealed record Spec(string Color, string Label, Kind Kind = Kind.Text);

        private static readonly Dictionary<string, Spec> Specs = Build();
        private static readonly ConcurrentDictionary<string, ImageSource> Cache = new(StringComparer.OrdinalIgnoreCase);
        public static int CacheCount => Cache.Count;   // для сводки [stats]
        private static readonly HashSet<string> Images = new(StringComparer.OrdinalIgnoreCase) { "png", "jpg", "jpeg", "gif", "webp", "bmp" };
        // у этих типов лучше системный значок (у программ и ярлыков он свой)
        private static readonly HashSet<string> SystemOnly = new(StringComparer.OrdinalIgnoreCase) { "exe", "lnk", "url", "ico", "msi", "scr" };

        private static Dictionary<string, Spec> Build()
        {
            var d = new Dictionary<string, Spec>(StringComparer.OrdinalIgnoreCase);
            void Add(string exts, string color, string label, Kind kind = Kind.Text)
            {
                foreach (var e in exts.Split(' ')) d[e] = new Spec(color, label, kind);
            }
            Add("js mjs cjs", "#F7DF1E", "JS");
            Add("ts", "#3178C6", "TS");
            Add("jsx", "#61DAFB", "JSX");
            Add("tsx", "#61DAFB", "TSX");
            Add("json", "#8BC34A", "{ }");
            Add("html htm", "#E34F26", "</>");
            Add("css", "#1572B6", "CSS");
            Add("py", "#3776AB", "PY");
            Add("cs", "#9B4F96", "C#");
            Add("cpp cc cxx hpp", "#00599C", "C++");
            Add("c", "#00599C", "C");
            Add("h", "#00599C", "H");
            Add("java", "#E76F00", "JAVA");
            Add("rs", "#DEA584", "RS");
            Add("go", "#00ADD8", "GO");
            Add("kt kts", "#7F52FF", "KT");
            Add("php", "#777BB4", "PHP");
            Add("rb", "#CC342D", "RB");
            Add("sh ps1 bat cmd", "#4EAA25", ">_");
            Add("md", "#42A5F5", "MD");
            Add("txt log", "#78909C", "TXT");
            Add("pdf", "#E53935", "PDF");
            Add("doc docx", "#2B579A", "W");
            Add("xls xlsx csv", "#217346", "X");
            Add("ppt pptx", "#D24726", "P");
            Add("zip rar 7z tar gz tgz bz2 xz", "#F9A825", "", Kind.Zip);
            Add("exe msi", "#607D8B", "EXE");
            Add("iso img", "#8D6E63", "ISO");
            Add("apk", "#3DDC84", "APK");
            Add("mp3 flac wav ogg m4a aac opus", "#EC407A", "", Kind.Note);
            Add("mp4 mkv avi mov webm wmv", "#7E57C2", "", Kind.Play);
            Add("png jpg jpeg gif webp svg bmp", "#26A69A", "IMG");
            Add("ttf otf woff woff2", "#5C6BC0", "Aa");
            Add("torrent", "#2E7D32", "TOR");
            // ещё частые типы загрузок
            Add("xml", "#FF6D00", "XML");
            Add("yaml yml toml ini cfg conf", "#6D4C41", "CFG");
            Add("sql db sqlite", "#00838F", "DB");
            Add("rtf odt", "#2B579A", "W");
            Add("ods", "#217346", "X");
            Add("odp key", "#D24726", "P");
            Add("epub mobi fb2 djvu", "#8E24AA", "BOOK");
            Add("psd", "#31A8FF", "PSD");
            Add("ai", "#FF9A00", "AI");
            Add("fig sketch xd", "#A259FF", "UI");
            Add("blend fbx obj stl glb gltf", "#EA7600", "3D");
            Add("heic avif tif tiff", "#26A69A", "IMG");
            Add("raw cr2 cr3 nef arw dng", "#00897B", "RAW");
            Add("dmg pkg", "#90A4AE", "DMG");
            Add("deb rpm appimage", "#E95420", "PKG");
            Add("jar", "#E76F00", "JAR");
            Add("dll sys bin", "#546E7A", "BIN");
            Add("reg vbs lua", "#4EAA25", ">_");
            Add("ipynb", "#F37626", "NB");
            Add("srt ass vtt", "#78909C", "SUB");
            Add("crx xpi vsix nupkg whl", "#455A64", "EXT");
            Add("flv 3gp mpg mpeg m4v", "#7E57C2", "", Kind.Play);
            Add("wma aiff aif mid midi", "#EC407A", "", Kind.Note);
            Add("zst lz lzma cab", "#F9A825", "", Kind.Zip);
            return d;
        }

        /// <summary>Расширение без точки («.JPG» → «jpg»); пусто, если его нет.</summary>
        public static string ExtOf(string name)
        {
            try { return Path.GetExtension(name ?? "").TrimStart('.').ToLowerInvariant(); }
            catch { return ""; }
        }

        /// <summary>Картинка, у которой можно взять миниатюру (svg декодер WPF не умеет).</summary>
        public static bool HasThumbnail(string name) => Images.Contains(ExtOf(name));

        /// <summary>Нужна ли плашка вместо системного значка (у exe, ярлыков и им подобных остаётся системный).</summary>
        public static bool PrefersBadge(string path) => !SystemOnly.Contains(ExtOf(path));

        /// <summary>Значок по имени или пути файла; null, если имени ещё нет.</summary>
        public static ImageSource ForName(string name)
        {
            if (string.IsNullOrWhiteSpace(name)) return null;
            return Cache.GetOrAdd(ExtOf(name), e => Draw(e));
        }

        /// <summary>Ключ значка для сравнения «поменялся ли он» (одно расширение — один рисунок).</summary>
        public static string KeyOf(string name) => string.IsNullOrWhiteSpace(name) ? "" : "." + ExtOf(name);

        /// <summary>Миниатюра картинки, декодируется в фоне (до 80 px по ширине); null при любой ошибке.</summary>
        public static Task<ImageSource> LoadThumbAsync(string path)
        {
            return Task.Run<ImageSource>(() =>
            {
                try
                {
                    var fi = new FileInfo(path);
                    if (!fi.Exists || fi.Length == 0 || fi.Length > 200L * 1024 * 1024) return null;
                    var bmp = new BitmapImage();
                    bmp.BeginInit();
                    bmp.CacheOption = BitmapCacheOption.OnLoad; // читаем целиком и отпускаем файл
                    bmp.CreateOptions = BitmapCreateOptions.IgnoreColorProfile;
                    bmp.DecodePixelWidth = 80;
                    // поток, а не Uri: в именах «#» и «%» Uri читает как фрагмент и экранирование, и картинка не открывалась
                    using (var fs = File.OpenRead(fi.FullName))
                    {
                        bmp.StreamSource = fs;
                        bmp.EndInit();
                    }
                    bmp.Freeze();
                    return bmp;
                }
                catch (Exception ex)
                {
                    Isle.Services.Journal.Debug("badge", "миниатюра не получилась: " + ex.GetType().Name);
                    return null;
                }
            });
        }

        // ───────────── рисование ─────────────

        private static ImageSource Draw(string ext)
        {
            Spec spec;
            if (ext.Length == 0) spec = new Spec("#78909C", "", Kind.Generic);
            else if (!Specs.TryGetValue(ext, out spec))
                spec = new Spec("#546E7A", ext.Length > 4 ? ext[..4].ToUpperInvariant() : ext.ToUpperInvariant());

            // на плашке — настоящее расширение (DOCX, MP4, RAR…), чтобы тип файла был виден сразу; длинные — условной подписью
            string label = ext.Length is > 0 and <= 4 ? ext.ToUpperInvariant() : spec.Label;
            var color = (Color)ColorConverter.ConvertFromString(spec.Color);
            bool darkInk = Luma(color) > 0.62;
            var ink = new SolidColorBrush(darkInk ? Color.FromRgb(0x1A, 0x1A, 0x1A) : Colors.White);
            ink.Freeze();

            var g = new DrawingGroup();
            var page = Geometry.Parse("M8,2 H26 L34,10 V36 A2,2 0 0 1 32,38 H8 A2,2 0 0 1 6,36 V4 A2,2 0 0 1 8,2 Z");
            var fill = new LinearGradientBrush(Lighten(color, 0.18), color, 90);
            fill.Freeze();
            g.Children.Add(new GeometryDrawing(fill, null, page));
            // загнутый уголок
            var foldBrush = new SolidColorBrush(Color.FromArgb(70, 0, 0, 0)); foldBrush.Freeze();
            g.Children.Add(new GeometryDrawing(foldBrush, null, Geometry.Parse("M26,2 V8 A2,2 0 0 0 28,10 H34 Z")));
            var shine = new SolidColorBrush(Color.FromArgb(60, 255, 255, 255)); shine.Freeze();
            g.Children.Add(new GeometryDrawing(shine, null, Geometry.Parse("M26,2 L34,10 H28 A2,2 0 0 1 26,8 Z")));

            switch (spec.Kind)
            {
                case Kind.Text:
                    AddLabel(g, label, ink, 20, 25.5, 27, 15);
                    break;
            }
            // у архивов, музыки и видео — уменьшенный значок сверху и расширение под ним
            var icon = new DrawingGroup { Transform = new ScaleTransform(0.6, 0.6, 20, 5) };
            var outer = g; g = icon;
            switch (spec.Kind)
            {
                case Kind.Zip:
                    // «молния»: вертикальная дорожка из шашечек от верха листа и язычок
                    var dark = new SolidColorBrush(Color.FromArgb(200, 0x1A, 0x1A, 0x1A)); dark.Freeze();
                    for (int i = 0; i < 6; i++)
                        g.Children.Add(new GeometryDrawing(i % 2 == 0 ? dark : ink, null, new RectangleGeometry(new Rect(i % 2 == 0 ? 17.5 : 20.5, 3 + i * 3, 3, 3))));
                    g.Children.Add(new GeometryDrawing(dark, null, new RectangleGeometry(new Rect(16.5, 22, 7, 8), 2, 2)));
                    var tab = new SolidColorBrush(color); tab.Freeze();
                    g.Children.Add(new GeometryDrawing(tab, null, new RectangleGeometry(new Rect(18.5, 24, 3, 4), 1, 1)));
                    break;
                case Kind.Note:
                    var note = new GeometryGroup { FillRule = FillRule.Nonzero };
                    note.Children.Add(new EllipseGeometry(new Point(16.5, 29), 4, 3.2));
                    note.Children.Add(new RectangleGeometry(new Rect(19.6, 14, 1.9, 15)));
                    note.Children.Add(Geometry.Parse("M21.5,14 C26,15 27.5,17.5 26.5,22 C26,19.5 24,18.5 21.5,18.5 Z"));
                    g.Children.Add(new GeometryDrawing(ink, null, note));
                    break;
                case Kind.Play:
                    var pen = new Pen(ink, 2.4) { LineJoin = PenLineJoin.Round };
                    pen.Freeze();
                    g.Children.Add(new GeometryDrawing(ink, pen, Geometry.Parse("M16,16 L27.5,24 L16,32 Z")));
                    break;
                case Kind.Generic:
                    // общий значок файла: три строчки «текста»
                    for (int i = 0; i < 3; i++)
                        g.Children.Add(new GeometryDrawing(ink, null, new RectangleGeometry(new Rect(12, 18 + i * 5, i == 2 ? 10 : 16, 2), 1, 1)));
                    break;
            }
            g = outer;
            if (spec.Kind is Kind.Zip or Kind.Note or Kind.Play)
            {
                icon.Freeze();
                g.Children.Add(icon);
                AddLabel(g, label, ink, 20, 30, 27, 11);
            }
            else if (spec.Kind == Kind.Generic) { icon.Transform = null; icon.Freeze(); g.Children.Add(icon); }
            // фиксируем границы 40×40
            g.Children.Add(new GeometryDrawing(Brushes.Transparent, null, new RectangleGeometry(new Rect(0, 0, 40, 40))));
            g.Freeze();
            var img = new DrawingImage(g);
            img.Freeze();
            return img;
        }

        /// <summary>Подпись из контуров букв (векторная), по центру точки (cx, cy), влезает в maxW.</summary>
        private static void AddLabel(DrawingGroup g, string text, Brush ink, double cx, double cy, double maxW, double size)
        {
            if (string.IsNullOrEmpty(text)) return;
            var face = new Typeface(new FontFamily("Segoe UI"), FontStyles.Normal, FontWeights.Bold, FontStretches.Normal);
            FormattedText Make(double s) => new(text, CultureInfo.InvariantCulture, FlowDirection.LeftToRight, face, s, ink, 1.0);
            var ft = Make(size);
            while (ft.WidthIncludingTrailingWhitespace > maxW && size > 6) { size -= 0.5; ft = Make(size); }
            var geo = ft.BuildGeometry(new Point(cx - ft.Width / 2, cy - ft.Height / 2));
            geo.Freeze();
            g.Children.Add(new GeometryDrawing(ink, null, geo));
        }

        private static double Luma(Color c) => (0.299 * c.R + 0.587 * c.G + 0.114 * c.B) / 255.0;

        private static Color Lighten(Color c, double k) => Color.FromRgb(
            (byte)(c.R + (255 - c.R) * k), (byte)(c.G + (255 - c.G) * k), (byte)(c.B + (255 - c.B) * k));
    }
}
