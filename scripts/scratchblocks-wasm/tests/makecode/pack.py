#!/usr/bin/env python3
"""Packs punkte.blocks the way the MakeCode editors save a project.

.hex   program records, then a magic number with the lengths of a JSON header
       and of the LZMA-packed source, then both in 16-byte records
.mkcd  LZMA over JSON
"""
import json, lzma, pathlib, struct

here = pathlib.Path(__file__).resolve().parent
name = json.dumps({"name": "Punkte sammeln"})
files = {"main.blocks": (here / "punkte.blocks").read_text(), "main.ts": "", "pxt.json": name}
text, head = json.dumps(files).encode(), name.encode()
pack = lambda data: lzma.compress(data, format=lzma.FORMAT_ALONE)


def record(address, data):
    line = bytes([len(data), address >> 8 & 255, address & 255, 0]) + data
    return ":" + (line + bytes([-sum(line) & 255])).hex().upper()


packed = pack(head + text)
meta = json.dumps({"compression": "LZMA", "headerSize": len(head), "textSize": len(text), "target": "calliopemini"}).encode()
source = meta + packed
source += b"\0" * (-len(source) % 16)
lines = [":020000040000FA", record(0, bytes(range(16)))]
lines.append(record(0, bytes.fromhex("41140E2FB82FA2BB") + struct.pack("<HIH", len(meta), len(packed), 0)))
lines += [record(i + 16 & 65535, source[i:i + 16]) for i in range(0, len(source), 16)]
(here / "punkte.hex").write_text("\n".join(lines + [":00000001FF"]) + "\n")
target = {"targetVersions": {"targetId": "microbit"}}
(here / "punkte.mkcd").write_bytes(pack(json.dumps({"meta": target, "source": json.dumps(files)}).encode()))
