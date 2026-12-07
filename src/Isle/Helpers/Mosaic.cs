using System;

namespace Isle.Helpers
{
    /// <summary>Пикселизация (мозаика) — крупные квадраты со средним цветом: текст под ними не прочитать.</summary>
    public static class Mosaic
    {
        /// <summary>Размер квадрата для картинки w×h: чем больше снимок, тем крупнее, но не меньше 8 px.</summary>
        public static int BlockFor(int w, int h) => Math.Max(8, (int)(Math.Max(w, h) / 70.0));

        /// <summary>
        /// Размер квадрата для рамки w×h (в пикселях снимка): маленькое сообщение — мелкие квадраты,
        /// большой блок — крупнее, но не больше 24 px: в рамке почти всегда обычный текст, и огромные квадраты на нём
        /// выглядят грубо. Примерно 10 квадратов по короткой стороне, от 6 до 24 px.
        /// </summary>
        public static int BlockForPatch(int w, int h)
        {
            int b = (int)Math.Round(Math.Min(w, h) / 10.0);
            b = Math.Clamp(b, 6, 24);
            return b <= 12 ? b : b - b % 4; // крупные — ступеньками, чтобы при растягивании рамки сетка не дрожала
        }

        /// <summary>
        /// Квадраты для куска r (в пикселях BGRA-буфера w×h): по одному пикселю на квадрат — средний цвет всех его пикселей
        /// (у очень крупных квадратов — каждый 2-й/3-й, до 16×16 точек). Раньше брались лишь 4×4 точки: на тексте и интерфейсе
        /// они попадали то в белый фон, то в штрих буквы — квадраты выходили резко белыми и чёрными вместо честного среднего.
        /// Получается крошечная картинка cw×ch, её растягивают «без сглаживания».
        /// </summary>
        public static byte[] Cells(byte[] px, int w, int h, int rx, int ry, int rw, int rh, int block, out int cw, out int ch)
        {
            cw = Math.Max(1, (rw + block - 1) / block);
            ch = Math.Max(1, (rh + block - 1) / block);
            var dst = new byte[cw * ch * 4];
            int step = Math.Max(1, (block + 15) / 16);
            for (int cy = 0; cy < ch; cy++)
                for (int cx = 0; cx < cw; cx++)
                {
                    int x0 = rx + cx * block, y0 = ry + cy * block;
                    int xe = Math.Min(Math.Min(x0 + block, rx + rw), w), ye = Math.Min(Math.Min(y0 + block, ry + rh), h);
                    x0 = Math.Clamp(x0, 0, w - 1); y0 = Math.Clamp(y0, 0, h - 1);
                    if (xe <= x0) xe = x0 + 1;
                    if (ye <= y0) ye = y0 + 1;
                    long sb = 0, sg = 0, sr = 0; int n = 0;
                    for (int y = y0 + (step >> 1); y < ye; y += step)
                    {
                        int row = y * w;
                        for (int x = x0 + (step >> 1); x < xe; x += step)
                        {
                            int k = (row + x) * 4;
                            sb += px[k]; sg += px[k + 1]; sr += px[k + 2]; n++;
                        }
                    }
                    if (n == 0) { int k = (y0 * w + x0) * 4; sb = px[k]; sg = px[k + 1]; sr = px[k + 2]; n = 1; }
                    int d = (cy * cw + cx) * 4;
                    dst[d] = (byte)(sb / n); dst[d + 1] = (byte)(sg / n); dst[d + 2] = (byte)(sr / n); dst[d + 3] = 255;
                }
            return dst;
        }

    }
}

namespace Isle.Helpers
{
    /// <summary>
    /// Живая мозаика прямо в пикселях картинки: пока тянешь рамку, внутри неё — квадраты, снаружи — исходные пиксели
    /// (восстанавливаются из снимка, сделанного в начале перетаскивания). Никаких слоёв поверх — ни следов, ни затемнений.
    /// </summary>
    public sealed class LiveMosaic
    {
        private readonly System.Windows.Media.Imaging.WriteableBitmap _bmp;
        private readonly byte[] _before;   // пиксели до этого перетаскивания
        private System.Windows.Int32Rect _cur = System.Windows.Int32Rect.Empty;
        private readonly int _w, _h;
        // квадраты считаются лениво, только для рамки, и запоминаются: вся картинка сразу в квадраты при нажатии
        // раньше занимала заметное время на UI-потоке (на 4K — десятки миллисекунд, и тянуть рамку начинало с рывка)
        private readonly int _block;
        private readonly int _bw, _bh;     // размер сетки квадратов в штуках
        private readonly byte[] _avg;      // средний цвет квадрата: B, G, R (3 байта на квадрат)
        private readonly bool[] _have;     // посчитан ли средний цвет квадрата

        public LiveMosaic(System.Windows.Media.Imaging.WriteableBitmap bmp)
        {
            _bmp = bmp; _w = bmp.PixelWidth; _h = bmp.PixelHeight;
            _before = new byte[_w * _h * 4];
            bmp.CopyPixels(_before, _w * 4, 0);
            _block = Mosaic.BlockFor(_w, _h);
            _bw = (_w + _block - 1) / _block;
            _bh = (_h + _block - 1) / _block;
            _avg = new byte[_bw * _bh * 3];
            _have = new bool[_bw * _bh];
        }

        /// <summary>Рамка в пикселях картинки (обрезается по краям).</summary>
        public System.Windows.Int32Rect Clamp(double x, double y, double width, double height)
        {
            int x0 = Math.Clamp((int)Math.Floor(x), 0, _w), y0 = Math.Clamp((int)Math.Floor(y), 0, _h);
            int x1 = Math.Clamp((int)Math.Ceiling(x + width), 0, _w), y1 = Math.Clamp((int)Math.Ceiling(y + height), 0, _h);
            return new System.Windows.Int32Rect(x0, y0, x1 - x0, y1 - y0);
        }

        /// <summary>Показать мозаику в рамке r: старую рамку вернуть к исходным пикселям, новую — заполнить квадратами.</summary>
        public void Show(System.Windows.Int32Rect r)
        {
            if (!_cur.IsEmpty && _cur.Width > 0 && _cur.Height > 0) Write(_cur, _before);
            _cur = r;
            if (r.Width > 0 && r.Height > 0) _bmp.WritePixels(r, MosaicPatch(r), r.Width * 4, 0);
        }

        /// <summary>Квадраты для рамки r (только её кусок): те же средние цвета, что и для всей картинки.</summary>
        private byte[] MosaicPatch(System.Windows.Int32Rect r)
        {
            var patch = new byte[r.Width * r.Height * 4];
            int bx0 = r.X / _block, bx1 = (r.X + r.Width - 1) / _block;
            int by0 = r.Y / _block, by1 = (r.Y + r.Height - 1) / _block;
            for (int by = by0; by <= by1; by++)
                for (int bx = bx0; bx <= bx1; bx++)
                {
                    int bi = by * _bw + bx;
                    if (!_have[bi]) ComputeAverage(bx, by, bi);
                    byte b = _avg[bi * 3], g = _avg[bi * 3 + 1], rr = _avg[bi * 3 + 2];
                    // пересечение квадрата с рамкой
                    int x0 = Math.Max(r.X, bx * _block), x1 = Math.Min(r.X + r.Width, Math.Min(_w, (bx + 1) * _block));
                    int y0 = Math.Max(r.Y, by * _block), y1 = Math.Min(r.Y + r.Height, Math.Min(_h, (by + 1) * _block));
                    for (int y = y0; y < y1; y++)
                        for (int x = x0; x < x1; x++)
                        {
                            int i = ((y - r.Y) * r.Width + (x - r.X)) * 4;
                            patch[i] = b; patch[i + 1] = g; patch[i + 2] = rr; patch[i + 3] = 255;
                        }
                }
            return patch;
        }

        /// <summary>Средний цвет квадрата (bx, by) по исходным пикселям (квадрат — от левого верхнего угла картинки).</summary>
        private void ComputeAverage(int bx, int by, int bi)
        {
            int x0 = bx * _block, y0 = by * _block;
            int bw = Math.Min(_block, _w - x0), bh = Math.Min(_block, _h - y0);
            long sb = 0, sg = 0, sr = 0; int n = bw * bh;
            for (int y = 0; y < bh; y++)
            {
                int row = (y0 + y) * _w * 4 + x0 * 4;
                for (int x = 0; x < bw; x++) { int i = row + x * 4; sb += _before[i]; sg += _before[i + 1]; sr += _before[i + 2]; }
            }
            _avg[bi * 3] = (byte)(sb / n); _avg[bi * 3 + 1] = (byte)(sg / n); _avg[bi * 3 + 2] = (byte)(sr / n);
            _have[bi] = true;
        }

        /// <summary>Отменить показ (рамка слишком мала) — вернуть исходные пиксели.</summary>
        public void Cancel() => Show(System.Windows.Int32Rect.Empty);

        /// <summary>Действие отмены для итоговой рамки: вернуть то, что было до перетаскивания.</summary>
        public Action UndoFor(System.Windows.Int32Rect r)
        {
            var patch = Slice(_before, r);
            var bmp = _bmp;
            return () => { if (r.Width > 0 && r.Height > 0) bmp.WritePixels(r, patch, r.Width * 4, 0); };
        }

        private void Write(System.Windows.Int32Rect r, byte[] src) => _bmp.WritePixels(r, Slice(src, r), r.Width * 4, 0);

        private byte[] Slice(byte[] src, System.Windows.Int32Rect r)
        {
            var patch = new byte[Math.Max(0, r.Width * r.Height * 4)];
            for (int row = 0; row < r.Height; row++)
                Buffer.BlockCopy(src, ((r.Y + row) * _w + r.X) * 4, patch, row * r.Width * 4, r.Width * 4);
            return patch;
        }
    }
}
