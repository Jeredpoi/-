"""Ужать модель ONNX для Isle: веса f32 → f16, остальное как есть. Распаковка — unpack() в src/ocr.rs.

    python pack.py модель.onnx модель.bin

Модели: PaddlePaddle/PP-OCRv5_mobile_det_onnx и PaddlePaddle/eslav_PP-OCRv5_mobile_rec_onnx (Apache 2.0).
Файл: пары «u32 длина, байты как есть» и «u32 число весов, веса f16».
"""
import struct
import sys


def varint(b, i):
    r = s = 0
    while True:
        c = b[i]
        i += 1
        r |= (c & 127) << s
        s += 7
        if c < 128:
            return r, i


def fields(b, i, end):
    while i < end:
        k, i = varint(b, i)
        w = k & 7
        if w == 0:
            v, i = varint(b, i)
            yield k >> 3, v, i, i
        elif w == 2:
            n, i = varint(b, i)
            yield k >> 3, None, i, i + n
            i += n
        else:
            n = 4 if w == 5 else 8
            yield k >> 3, None, i, i + n
            i += n


def tensor(b, i, end):
    kind, raw = 0, None
    for k, v, s, e in fields(b, i, end):
        if k == 2:
            kind = v
        if k == 9:
            raw = (s, e)
    if kind == 1 and raw and raw[1] - raw[0] >= 1024:
        yield raw


def weights(b):
    for k, _, s, e in fields(b, 0, len(b)):
        if k != 7:  # graph
            continue
        for k, _, s1, e1 in fields(b, s, e):
            if k == 5:  # initializer
                yield from tensor(b, s1, e1)
            if k == 1:  # node → attribute → t
                for k, _, s2, e2 in fields(b, s1, e1):
                    if k == 5:
                        for k, _, s3, e3 in fields(b, s2, e2):
                            if k == 5:
                                yield from tensor(b, s3, e3)


b = open(sys.argv[1], "rb").read()
out, at = bytearray(), 0
for s, e in sorted(weights(b)):
    n = (e - s) // 4
    out += struct.pack("<I", s - at) + b[at:s]
    out += struct.pack("<I", n) + struct.pack(f"<{n}e", *struct.unpack(f"<{n}f", b[s:e]))
    at = e
out += struct.pack("<I", len(b) - at) + b[at:]
open(sys.argv[2], "wb").write(out)
print(len(b), "→", len(out))
