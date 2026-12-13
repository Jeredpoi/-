using System;
using System.Reflection;
using System.Threading;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using Isle.Helpers;
using Isle.Overlays;
using Isle.Services;
using Xunit;

namespace Isle.Tests
{
    /// <summary>Настоящий слой снимка без показа окна: EnterMarkup, ShowPatch, SetArea, ComposeFull вызываются как при работе.</summary>
    internal sealed class ShotRig : IDisposable
    {
        private const BindingFlags F = BindingFlags.Instance | BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public;
        public readonly CaptureOverlay O;
        private readonly object _lock, _queue;
        private readonly object _oldSettings;
        public readonly byte[] Px; public readonly int W, H;

        public ShotRig(int w, int h, double scale)
        {
            W = w; H = h;
            // журнал пользователя тестами не засоряем: пока держим замок, на диск ничего не уйдёт, потом очередь выбрасываем
            _lock = typeof(Journal).GetField("FileLock", F).GetValue(null);
            _queue = typeof(Journal).GetField("Queue", F).GetValue(null);
            Monitor.Enter(_lock);
            var cur = typeof(AppSettings).GetField("_current", F);
            _oldSettings = cur.GetValue(null);
            cur.SetValue(null, new AppSettings { CaptureComposition = false, CaptureGpuRender = false });
            Px = Checker(w, h);
            var bmp = BitmapSource.Create(w, h, 96, 96, PixelFormats.Bgr32, null, Px, w * 4);
            bmp.Freeze();
            O = (CaptureOverlay)typeof(CaptureOverlay).GetConstructors(F)[0].Invoke(new object[] { bmp, new Int32Rect(0, 0, w, h), CaptureMode.Region });
            var root = (Grid)Get("_root");
            root.Width = w / scale; root.Height = h / scale;
            root.Measure(new Size(root.Width, root.Height)); root.Arrange(new Rect(0, 0, root.Width, root.Height)); root.UpdateLayout();
        }

        /// <summary>Худший случай для мозаики: каждый пиксель чёрный или белый, среднее — серое. Всё чёрно-белое в итоге — утечка.</summary>
        public static byte[] Checker(int w, int h)
        {
            var px = new byte[w * h * 4];
            for (int y = 0; y < h; y++)
                for (int x = 0; x < w; x++)
                { int i = (y * w + x) * 4; px[i] = px[i + 1] = px[i + 2] = (byte)((((x >> 1) ^ (y >> 1)) & 1) * 255); px[i + 3] = 255; }
            return px;
        }

        public object Get(string n) => typeof(CaptureOverlay).GetField(n, F).GetValue(O);
        public void Set(string n, object v) => typeof(CaptureOverlay).GetField(n, F).SetValue(O, v);
        public object Call(string n, params object[] a) => typeof(CaptureOverlay).GetMethod(n, F, null, Array.ConvertAll(a, x => x.GetType()), null).Invoke(O, a);

        public void Select(Rect r)
        {
            var crop = (Int32Rect)Call("PixelRect", r);
            var cb = new CroppedBitmap((BitmapSource)Get("_shot"), crop); cb.Freeze();
            Set("_cropX", crop.X); Set("_cropY", crop.Y);
            typeof(CaptureOverlay).GetMethod("EnterMarkup", F).Invoke(O, new object[] { r, cb });
        }

        public MosaicTiles Mosaic(Point from, Point to, bool final = true)
        {
            Call("EnsureMosaic");
            Set("_from", from);
            Set("_livePx", Int32Rect.Empty);
            var p = new MosaicTiles();
            ((Canvas)Get("_patches")).Children.Add(p);
            typeof(CaptureOverlay).GetMethod("ShowPatch", F).Invoke(O, new object[] { new Rect(from, to), p, final });
            return p;
        }

        public byte[] Compose(out int w, out int h)
        {
            ((UIElement)Get("_outline")).Visibility = Visibility.Hidden;
            var page = (Grid)Get("_page");
            var area = (Rect)Get("_area");
            var content = new Grid { Width = area.Width, Height = area.Height };
            while (page.Children.Count > 0) { var c = page.Children[0]; page.Children.RemoveAt(0); content.Children.Add(c); }
            content.Measure(new Size(area.Width, area.Height)); content.Arrange(new Rect(0, 0, area.Width, area.Height)); content.UpdateLayout();
            var bmp = (BitmapSource)typeof(CaptureOverlay).GetMethod("ComposeFull", F).Invoke(O, new object[] { content, null });
            return ScreenTools.Bgra(bmp, out w, out h);
        }

        public void Dispose()
        {
            try { O.Close(); } catch { }
            typeof(AppSettings).GetField("_current", F).SetValue(null, _oldSettings);
            _queue.GetType().GetMethod("Clear").Invoke(_queue, null);
            Monitor.Exit(_lock);
        }

        public static void Sta(Action a)
        {
            Exception err = null;
            var t = new Thread(() => { try { a(); } catch (Exception ex) { err = ex; } finally { System.Windows.Threading.Dispatcher.CurrentDispatcher.InvokeShutdown(); } });
            t.SetApartmentState(ApartmentState.STA); t.Start(); t.Join();
            if (err != null) throw new Xunit.Sdk.XunitException(err.ToString());
        }
    }

    /// <summary>Отдельно от остальных: слой снимка на время теста подменяет настройки и придерживает журнал.</summary>
    [CollectionDefinition("shot", DisableParallelization = true)]
    public class ShotCollection { }

    [Collection("shot")]
    public class ShotTests
    {
        /// <summary>Внутри прямоугольника каждый пиксель — серое среднее (фон чёрно-белый: иной цвет значит, что снимок просвечивает).</summary>
        private static void AssertHidden(byte[] px, int w, int x0, int y0, int x1, int y1, int tolerance, string what)
        {
            for (int y = y0; y < y1; y++)
                for (int x = x0; x < x1; x++)
                    Assert.True(Math.Abs(px[(y * w + x) * 4] - 127) <= tolerance, what + ": просвечивает пиксель " + x + "," + y + " = " + px[(y * w + x) * 4]);
        }

        private static void AssertSource(ShotRig r, byte[] px, int w, int ox, int oy, int x, int y) =>
            Assert.Equal(r.Px[((y + oy) * r.W + x + ox) * 4], px[(y * w + x) * 4]);

        // ---------- итоговая картинка ----------

        [Theory]
        [InlineData(1.0)] [InlineData(1.25)] [InlineData(1.5)] [InlineData(1.75)]
        public void SavedImageHidesExactlyTheFrame(double s) => ShotRig.Sta(() =>
        {
            using var r = new ShotRig(1000, 700, s);
            r.Select(new Rect(100 / s, 60 / s, 700 / s, 500 / s));
            r.Mosaic(new Point(50 / s, 40 / s), new Point(551 / s, 399 / s));
            var px = r.Compose(out int w, out int h);
            Assert.Equal((700, 500), (w, h));
            AssertHidden(px, w, 50, 40, 551, 399, 3, "масштаб " + s);
            // за рамкой (на пиксель дальше: доли точки могут расширить рамку на 1 px) — исходный снимок пиксель в пиксель
            for (int x = 0; x < w; x++) { AssertSource(r, px, w, 100, 60, x, 38); AssertSource(r, px, w, 100, 60, x, 400); }
            for (int y = 0; y < h; y++) { AssertSource(r, px, w, 100, 60, 48, y); AssertSource(r, px, w, 100, 60, 552, y); }
        });

        /// <summary>Область до края экрана: курсор стоит на последнем пикселе, область в пикселях на 1 больше — границы кусочков дробные.</summary>
        [Theory]
        [InlineData(1.0, false)] [InlineData(1.25, false)] [InlineData(1.5, false)] [InlineData(1.75, false)]
        [InlineData(1.0, true)] [InlineData(1.25, true)] [InlineData(1.5, true)] [InlineData(1.75, true)]
        public void NoSeamsWhenAreaTouchesScreenEdge(double s, bool stretchedLater) => ShotRig.Sta(() =>
        {
            using var r = new ShotRig(1000, 700, s);
            var full = new Rect(100 / s, 60 / s, 899 / s, 639 / s);
            r.Select(stretchedLater ? new Rect(100 / s, 60 / s, 700 / s, 500 / s) : full);
            r.Mosaic(new Point(50 / s, 40 / s), new Point(551 / s, 399 / s));
            if (stretchedLater) r.Call("SetArea", full);
            var px = r.Compose(out int w, out int h);
            Assert.Equal((900, 640), (w, h));
            AssertHidden(px, w, 52, 42, 549, 397, 3, "масштаб " + s);
        });

        [Fact]
        public void MosaicStaysOnPlaceWhenAreaIsResized() => ShotRig.Sta(() =>
        {
            const double s = 1.25;
            using var r = new ShotRig(1000, 700, s);
            r.Select(new Rect(200 / s, 100 / s, 600 / s, 400 / s));
            r.Mosaic(new Point(400 / s, 300 / s), new Point(160 / s, 80 / s)); // тянули вверх-влево
            r.Call("SetArea", new Rect(120 / s, 40 / s, 700 / s, 500 / s));
            var px = r.Compose(out int w, out _);
            AssertHidden(px, w, 160 + 80, 80 + 60, 400 + 80, 300 + 60, 3, "после растягивания");
            for (int x = 0; x < w; x++) AssertSource(r, px, w, 120, 40, x, 138);
        });

        /// <summary>Enter, пока тянут точку: обрезка пометок по новой рамке не должна открыть мозаику в сохранённой старой области.</summary>
        [Fact]
        public void EnterDuringHandleDragKeepsMosaic() => ShotRig.Sta(() =>
        {
            const double s = 1.25;
            using var r = new ShotRig(1000, 700, s);
            r.Select(new Rect(100 / s, 60 / s, 700 / s, 500 / s));
            r.Mosaic(new Point(50 / s, 40 / s), new Point(551 / s, 399 / s));
            r.Set("_dragHandle", 3);
            r.Call("ClipMarks", new Rect(100 / s, 60 / s, 300 / s, 500 / s));
            r.Call("FinishDrag");
            Assert.Equal(-1, r.Get("_dragHandle"));
            AssertHidden(r.Compose(out int w, out _), w, 50, 40, 551, 399, 3, "Enter при растягивании");
        });

        [Fact]
        public void OverlappingMosaicsAndUndo() => ShotRig.Sta(() =>
        {
            using var r = new ShotRig(600, 400, 1);
            r.Select(new Rect(0, 0, 600, 400));
            r.Mosaic(new Point(40, 40), new Point(340, 300));
            var second = r.Mosaic(new Point(200, 100), new Point(560, 380));
            var gone = r.Mosaic(new Point(0, 0), new Point(600, 400));
            r.Call("RemovePatch", gone);
            var px = r.Compose(out int w, out _);
            AssertHidden(px, w, 40, 40, 340, 300, 3, "первая");
            AssertHidden(px, w, 200, 100, 560, 380, 3, "вторая");
            for (int x = 0; x < 600; x++) AssertSource(r, px, w, 0, 0, x, 20); // отменённая не оставила следа
        });

        [Theory]
        [InlineData(1.0)] [InlineData(1.25)]
        public void PixelRectStaysInsideAndReachesEdges(double s) => ShotRig.Sta(() =>
        {
            using var r = new ShotRig(1000, 700, s);
            Assert.Equal(new Int32Rect(0, 0, 1000, 700), r.Call("PixelRect", new Rect(0, 0, 999 / s, 699 / s)));
            Assert.Equal(new Int32Rect(999, 699, 1, 1), r.Call("PixelRect", new Rect(1000 / s, 700 / s, 0, 0)));
            Assert.Equal(new Int32Rect(10, 20, 1, 300), r.Call("PixelRect", new Rect(10 / s, 20 / s, 0, 300 / s)));
        });

        // ---------- квадраты ----------

        [Theory]
        [InlineData(1, 1, 6)] [InlineData(1, 500, 6)] [InlineData(500, 1, 6)] [InlineData(99, 99, 10)] [InlineData(120, 400, 12)]
        [InlineData(149, 150, 12)] [InlineData(199, 300, 20)] [InlineData(3840, 2160, 24)]
        public void PatchBlockSizes(int w, int h, int expected)
        {
            int b = Mosaic.BlockForPatch(w, h);
            Assert.InRange(b, 6, 24);
            Assert.Equal(expected, b);
        }

        [Fact]
        public void CellsAreTrueAverage()
        {
            const int w = 23, h = 17, b = 6;
            var px = new byte[w * h * 4];
            new Random(7).NextBytes(px);
            var cells = Mosaic.Cells(px, w, h, 0, 0, w, h, b, out int cw, out int ch);
            Assert.Equal((4, 3), (cw, ch));
            for (int cy = 0; cy < ch; cy++)
                for (int cx = 0; cx < cw; cx++)
                    for (int c = 0; c < 3; c++)
                    {
                        long sum = 0; int n = 0;
                        for (int y = cy * b; y < Math.Min(h, cy * b + b); y++)
                            for (int x = cx * b; x < Math.Min(w, cx * b + b); x++) { sum += px[(y * w + x) * 4 + c]; n++; }
                        Assert.Equal((byte)(sum / n), cells[(cy * cw + cx) * 4 + c]);
                        Assert.Equal(255, cells[(cy * cw + cx) * 4 + 3]);
                    }
        }

        [Fact]
        public void CellsDoNotReadOutsideBitmap()
        {
            var px = ShotRig.Checker(5, 5);
            foreach (int b in new[] { 6, 8, 12, 16, 20, 24 })
                foreach (var (x, y, rw, rh) in new[] { (0, 0, 1, 1), (4, 4, 1, 1), (0, 0, 0, 0), (4, 0, 1, 5), (3, 3, 40, 40), (-3, -3, 8, 8), (5, 5, 1, 1) })
                {
                    var cells = Mosaic.Cells(px, 5, 5, x, y, rw, rh, b, out int cw, out int ch);
                    Assert.True(cw >= 1 && ch >= 1 && cells.Length == cw * ch * 4);
                }
        }

        // ---------- плитка: рамку тянут во все стороны ----------

        [Fact]
        public void TilesCoverTheFrameWithoutHolesWhileDragging() => ShotRig.Sta(() =>
        {
            const int W = 301, H = 211;
            var px = ShotRig.Checker(W, H);
            var rnd = new Random(3);
            foreach (int block in new[] { 6, 12, 24 })
                foreach (var (ax, ay) in new[] { (150, 100), (0, 0), (W, H), (7, H) })
                {
                    var tiles = new MosaicTiles();
                    var shown = new System.Collections.Generic.Dictionary<(int, int), (Int32Rect r, byte[] cells)>();
                    tiles.TileSet += (k, r, cells, cw, ch) => shown[k] = (r, cells);
                    tiles.TileGone += k => shown.Remove(k);
                    tiles.Cleared += () => shown.Clear();
                    for (int step = 0; step < 40; step++)
                    {
                        int bx = rnd.Next(0, W + 1), by = rnd.Next(0, H + 1);
                        var ir = new Int32Rect(Math.Min(ax, bx), Math.Min(ay, by), Math.Abs(ax - bx), Math.Abs(ay - by));
                        if (ir.Width == 0 || ir.Height == 0) { tiles.Reset(); Assert.Empty(shown); continue; }
                        bool final = step % 5 == 4;
                        tiles.Update(px, W, H, ax, ay, ir, block, 1.25, final);
                        Assert.Equal(tiles.Count, shown.Count);
                        var hits = new byte[W * H];
                        foreach (var (r, _) in shown.Values)
                        {
                            Assert.True(r.X >= 0 && r.Y >= 0 && r.X + r.Width <= W && r.Y + r.Height <= H);
                            for (int y = r.Y; y < r.Y + r.Height; y++) for (int x = r.X; x < r.X + r.Width; x++) hits[y * W + x]++;
                        }
                        for (int y = ir.Y; y < ir.Y + ir.Height; y++)
                            for (int x = ir.X; x < ir.X + ir.Width; x++) Assert.Equal(1, hits[y * W + x]); // ровно один кусочек: без дыр и нахлёстов
                        Assert.Equal(final, tiles.Clip != null);

                        // то, что накопилось за перетаскивание, совпадает с мозаикой, построенной сразу
                        var fresh = new MosaicTiles(); int same = 0;
                        fresh.TileSet += (k, r, cells, cw, ch) => { Assert.Equal(r, shown[k].r); Assert.Equal(cells, shown[k].cells); same++; };
                        fresh.Update(px, W, H, ax, ay, ir, block, 1.25, true);
                        Assert.Equal(shown.Count, same);
                    }
                }
        });

        // ---------- мозаика редактора ----------

        [Fact]
        public void EditorMosaicShowsRestoresAndUndoes() => ShotRig.Sta(() =>
        {
            const int W = 203, H = 101;
            var px = new byte[W * H * 4];
            new Random(5).NextBytes(px);
            for (int i = 3; i < px.Length; i += 4) px[i] = 255;
            var bmp = new WriteableBitmap(BitmapSource.Create(W, H, 96, 96, PixelFormats.Bgra32, null, px, W * 4));
            byte[] Now() { var b = new byte[W * H * 4]; bmp.CopyPixels(b, W * 4, 0); return b; }

            var live = new LiveMosaic(bmp);
            Assert.Equal(new Int32Rect(0, 0, W, H), live.Clamp(-5, -5, 1000, 1000));
            Assert.Equal(0, live.Clamp(W, 10, 0, 5).Width);
            live.Show(live.Clamp(0, 0, W, H));
            live.Show(live.Clamp(W - 1, 0, 1, H)); // 1×N у самого края
            var frame = live.Clamp(30.5, 20.5, 60, 40);
            live.Show(frame);
            var dragged = Now();
            for (int y = 0; y < H; y++)
                for (int x = 0; x < W; x++)
                {
                    bool inside = x >= frame.X && x < frame.X + frame.Width && y >= frame.Y && y < frame.Y + frame.Height;
                    int i = (y * W + x) * 4;
                    if (!inside) Assert.Equal(px[i], dragged[i]);
                    // внутри весь квадрат одного цвета — исходных пикселей не осталось
                    else if (x > frame.X && x / 8 == (x - 1) / 8) Assert.Equal(dragged[i - 4], dragged[i]);
                }
            var undo = live.UndoFor(frame);
            var second = new LiveMosaic(bmp); // вторая поверх первой
            var r2 = second.Clamp(50, 30, 100, 60);
            second.Show(r2);
            second.UndoFor(r2)();
            Assert.Equal(dragged, Now());
            undo();
            Assert.Equal(px, Now());
            second.Cancel();
        });

        [Fact]
        public void OpaqueRemovesAlphaHoles()
        {
            var px = new byte[] { 10, 20, 30, 0, 40, 50, 60, 128 };
            var o = ScreenTools.Opaque(BitmapSource.Create(2, 1, 96, 96, PixelFormats.Bgra32, null, px, 8));
            Assert.True(o.IsFrozen);
            Assert.Equal(new byte[] { 10, 20, 30, 255, 40, 50, 60, 255 }, ScreenTools.Bgra(o, out _, out _));
        }
    }
}
