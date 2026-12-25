#!/usr/bin/env python3
"""Two files for the Lectern step: paper.pdf, one page with a dark box and a line of text, and
broken.pdf, which starts like a PDF and is nonsense after that.

    papers.py <folder>
"""
import sys
from pathlib import Path

PAGE = b"0.15 0.45 0.56 rg 72 500 468 200 re f 0 g BT /F1 36 Tf 72 420 Td (the moon is full) Tj ET"
OBJECTS = [
    b"<< /Type /Catalog /Pages 2 0 R >>",
    b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
    b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R"
    b" /Resources << /Font << /F1 5 0 R >> >> >>",
    b"<< /Length %d >>\nstream\n%s\nendstream" % (len(PAGE), PAGE),
    b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
]


def pdf():
    out = b"%PDF-1.4\n"
    starts = []
    for number, body in enumerate(OBJECTS, 1):
        starts.append(len(out))
        out += b"%d 0 obj\n%s\nendobj\n" % (number, body)
    table = len(out)
    out += b"xref\n0 %d\n0000000000 65535 f \n" % (len(OBJECTS) + 1)
    out += b"".join(b"%010d 00000 n \n" % at for at in starts)
    out += b"trailer\n<< /Size %d /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n" % (len(OBJECTS) + 1, table)
    return out


folder = Path(sys.argv[1])
(folder / "paper.pdf").write_bytes(pdf())
(folder / "broken.pdf").write_bytes(b"%PDF-1.7\n" + bytes(range(256)) * 64)
