"""把 console 下所有 .ps1 规范为 UTF-8 with BOM + CRLF（兼容 Windows PowerShell 5.1 中文解析）。
用法：python -I tools/normalize_ps1.py
"""
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BOM = bytes([0xEF, 0xBB, 0xBF])
CRLF = bytes([13, 10])
LF = bytes([10])
files = [ROOT / "build.ps1", *sorted((ROOT / "scripts").glob("*.ps1"))]
for f in files:
    raw = f.read_bytes()
    if raw.startswith(b"\xef\xbb\xbf"):
        raw = raw[3:]
    text = raw.decode("utf-8")
    text = text.replace("\r\n", "\n").replace("\r", "\n").replace("\n", "\r\n")
    f.write_bytes(b"\xef\xbb\xbf" + text.encode("utf-8"))
    data = f.read_bytes()
    bom = data[:3] == BOM
    crlf = data.count(CRLF)
    lf_only = data.count(LF) - crlf
    print(f"{f.relative_to(ROOT)}: BOM={bom} CRLF={crlf} bare_LF={lf_only} bytes={len(data)}")
