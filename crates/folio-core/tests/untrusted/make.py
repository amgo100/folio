"""Writes the hostile PDF figures of #376, #382 and #1809 beside this script.

    python3 crates/folio-core/tests/untrusted/make.py

- flate-bomb.pdf: a page whose content stream is 1 GB of zeros, compressed
  twice, which makes it a few kilobytes.
- deep-functions.pdf: a shading whose stitching function stitches the next,
  10,000 deep.
- deep-colour-spaces.pdf: a colour space whose alternate is the next, 10,000
  deep.
- shading-texture.pdf: a gradient that fills a square of a million points.
- mesh-triangle.pdf: a mesh of one triangle of 65,535 points a side.
- width-table.pdf: a font that gives the width of four billion characters.
- inline-image-ends.pdf: an inline image whose data ends in 300,000 places.
- inline-images-nested.pdf: 100,000 inline images, each of which has to be
  read to find where the one before it ends.

And hostile SVG drawings (#1814, #1821, #1846; `wide-filter.svg` is written by hand):

- masks-nested.svg: 8 masks, each of which draws the next twice, converted
  again for each use as they are sized by the shape they mask: drawn, as the
  test's 40 take the fuzzer too long.
- patterns-cycle.svg: three patterns that draw each other in a circle.
- links-cycle.svg: a gradient whose links end in a circle without it.
- tile-huge.svg: a pattern tile of 20,000 units a side on a small drawing,
  under groups that each take a layer.
- style-numbers.svg: a style sheet of 100,000 numbers.
"""

import struct
import zlib
from pathlib import Path

HERE = Path(__file__).parent
DEPTH = 10_000


def stream(entries, data):
    head = f"<< {entries} /Length {len(data)} >>\nstream\n"
    return head.encode() + data + b"\nendstream"


def pdf(page, content, packed=(), streams=()):
    """A PDF of one page, whose content stream is object 4; `packed` are
    objects 6 onwards, in the object stream 5, or `streams` are."""
    assert not (packed and streams)
    head, body = [], b""
    for i, item in enumerate(packed):
        head.append(f"{6 + i} {len(body)}")
        body += item.encode() + b" "
    head = (" ".join(head) + " ").encode()
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        f"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R {page} >>".encode(),
        content,
        stream(
            f"/Type /ObjStm /N {len(packed)} /First {len(head)} /Filter /FlateDecode",
            zlib.compress(head + body, 9),
        ),
        *streams,
    ]
    out, entries = b"%PDF-1.7\n", b"\0" * 7
    for i, item in enumerate(objects):
        entries += b"\1" + len(out).to_bytes(4, "big") + b"\0\0"
        out += f"{i + 1} 0 obj\n".encode() + item + b"\nendobj\n"
    for i in range(len(packed)):
        entries += b"\2" + (5).to_bytes(4, "big") + i.to_bytes(2, "big")
    number, start = 6 + len(packed) + len(streams), len(out)
    entries += b"\1" + start.to_bytes(4, "big") + b"\0\0"
    table = stream(
        f"/Type /XRef /Size {number + 1} /W [1 4 2] /Root 1 0 R /Filter /FlateDecode",
        zlib.compress(entries, 9),
    )
    out += f"{number} 0 obj\n".encode() + table + b"\nendobj\n"
    return out + f"startxref\n{start}\n%%EOF\n".encode()


def zeros(size):
    pack = zlib.compressobj(9)
    block = bytes(1 << 20)
    return b"".join(pack.compress(block) for _ in range(size >> 20)) + pack.flush()


bomb = stream("/Filter [/FlateDecode /FlateDecode]", zlib.compress(zeros(1 << 30), 9))
(HERE / "flate-bomb.pdf").write_bytes(pdf("", bomb))

functions = [
    f"<</FunctionType 3/Functions[{7 + i} 0 R]/Domain[0 1]/Bounds[]/Encode[0 1]>>"
    for i in range(DEPTH)
] + ["<</FunctionType 2/Domain[0 1]/C0[0 0 0]/C1[1 0 0]/N 1>>"]
shading = "/ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Function 6 0 R"
(HERE / "deep-functions.pdf").write_bytes(
    pdf(f"/Resources << /Shading << /S << {shading} >> >> >>", stream("", b"/S sh"), functions)
)

tint = "<</FunctionType 2/Domain[0 1]/C0[0]/C1[1]/N 1>>"
spaces = [f"[/Separation/Ink {7 + i} 0 R {tint}]" for i in range(DEPTH)] + ["[/DeviceGray]"]
(HERE / "deep-colour-spaces.pdf").write_bytes(
    pdf(
        "/Resources << /ColorSpace << /C 6 0 R >> >>",
        stream("", b"/C cs 0 scn 0 0 50 50 re f"),
        spaces,
    )
)

gradient = "/ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Function"
gradient += " << /FunctionType 2 /Domain [0 1] /C0 [0 0 0] /C1 [1 0 0] /N 1 >>"
(HERE / "shading-texture.pdf").write_bytes(
    pdf(
        f"/Resources << /Pattern << /P << /PatternType 2 /Shading << {gradient} >> >> >> >>",
        stream("", b"/Pattern cs /P scn 0 0 1000000 1000000 re f"),
    )
)

corners = [(0, 0, 0), (65535, 0, 128), (0, 65535, 255)]
mesh = stream(
    "/ShadingType 4 /ColorSpace /DeviceGray /BitsPerCoordinate 16 /BitsPerComponent 8"
    " /BitsPerFlag 8 /Decode [0 65535 -65535 100 0 1]",
    b"".join(struct.pack(">BHHB", 0, *corner) for corner in corners),
)
(HERE / "mesh-triangle.pdf").write_bytes(
    pdf("/Resources << /Shading << /S 6 0 R >> >>", stream("", b"/S sh"), streams=[mesh])
)

font = HERE.parents[3] / "third_party/ttf-parser/tests/fonts/demo.ttf"
descriptor = "/FontDescriptor << /Type /FontDescriptor /FontName /X /Flags 4 /FontFile2 6 0 R >>"
descendant = f"/Type /Font /Subtype /CIDFontType2 /BaseFont /X {descriptor} /W [0 4294967295 500]"
composite = "/Type /Font /Subtype /Type0 /BaseFont /X /Encoding /Identity-H"
(HERE / "width-table.pdf").write_bytes(
    pdf(
        f"/Resources << /Font << /F << {composite} /DescendantFonts [<< {descendant} >>] >> >> >>",
        stream("", b"BT /F 10 Tf <0001> Tj ET"),
        streams=[stream("", font.read_bytes())],
    )
)


def packed_content(content):
    return stream("/Filter /FlateDecode", zlib.compress(content, 9))


image = b"BI /W 1 /H 1 /CS /G /BPC 8 ID "
(HERE / "inline-image-ends.pdf").write_bytes(pdf("", packed_content(image + b"EI " * 300_000)))
(HERE / "inline-images-nested.pdf").write_bytes(
    pdf("", packed_content(b"BI ID x EI EI q " * 100_000))
)


def svg(defs, body):
    return (
        '<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">'
        f"<defs>{defs}</defs>{body}</svg>\n"
    )


SQUARE = "M0 0h50v50H0z"

masks = "".join(
    f'<mask id="m{i}">' + f'<path d="{SQUARE}" mask="url(#m{i + 1})"/>' * 2 + "</mask>"
    for i in range(8)
)
(HERE / "masks-nested.svg").write_text(
    svg(
        masks + f'<mask id="m8"><path d="{SQUARE}"/></mask>',
        f'<path d="{SQUARE}" mask="url(#m0)"/>',
    ),
    newline="\n",
)

patterns = "".join(
    f'<pattern id="p{i}" width="1" height="1">'
    f'<path d="{SQUARE}" fill="url(#p{(i + 1) % 3})"/></pattern>'
    for i in range(3)
)
(HERE / "patterns-cycle.svg").write_text(
    svg(patterns, f'<path d="{SQUARE}" fill="url(#p0)"/>'), newline="\n"
)

links = "".join(
    f'<linearGradient id="{a}" href="#{b}"/>' for a, b in ("ab", "bc", "cb")
)
(HERE / "links-cycle.svg").write_text(
    svg(links, f'<path d="{SQUARE}" fill="url(#a)"/>'), newline="\n"
)

tile = (
    '<pattern id="p" patternUnits="userSpaceOnUse" width="20000" height="20000">'
    '<path d="M0 0h20000v20000H0z" fill="#f00"/></pattern>'
)
(HERE / "tile-huge.svg").write_text(
    svg(
        tile,
        '<g opacity="0.9">' * 5 + '<path d="M0 0h50v100H0z" fill="url(#p)"/>' + "</g>" * 5,
    ),
    newline="\n",
)

(HERE / "attributes-many.svg").write_text(
    svg("", "<g" + "".join(f' a{i}=""' for i in range(3000)) + "/>"), newline="\n"
)
(HERE / "entities-often.svg").write_text(
    f'<!DOCTYPE svg [<!ENTITY e "{"x" * 1000}">]>\n'
    + svg("", f'<g id="{"&e;" * 2000}"/><text>{"&e;" * 2000}</text>'),
    newline="\n",
)

(HERE / "style-numbers.svg").write_text(
    svg(
        "<style>*{stroke-dasharray:" + "1 " * 100_000 + "}</style>",
        f'<path d="{SQUARE}"/>',
    ),
    newline="\n",
)
