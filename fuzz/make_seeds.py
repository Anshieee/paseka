"""Seed corpora of the fuzz targets (ADR-0087 E12a; the `assurance` workflow runs it before cargo fuzz).

usage: make_seeds.py --repo ROOT --e5 E5_FILE [--bge BGE_FILE] --texts SYNTHETIC_JSONL
                     --helper PASEKA_GARDEN_EMBED --out DIR

- the tiny BERT checkpoint of the garden-encoder CI job (ci/garden_encoder.py), converted by the
  real helper: a whole, sealed, valid weight file of a few hundred KB;
- the real e5-small and bge-m3 files' preambles and JSON headers (no blobs);
- tokenizer-only.uiw: the e5 file's tokenizer tensors and meta.tokenizer re-packed into a small
  valid weight file (format of crates/infer/src/weights/file.rs), sealed;
- texts of the kit (synthetic) and edge cases for the tokenizer;
- request and answer streams of the pipe, both protocols;
- config and blob bytes of the crafted small model of encoder_crafted;
- the parsers of other untrusted input (parser_seeds below): the repository's example TOML files,
  the Telegram ingress fixtures, the C13 and C14 valid fixtures, and small hand-made requests,
  responses, payloads and store files.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import struct
import subprocess
import sys
from pathlib import Path

MAGIC = b"ULEIINFW"


def preamble_header(path: Path) -> tuple[bytes, dict, int]:
    with open(path, "rb") as f:
        pre = f.read(64)
        n = struct.unpack("<Q", pre[16:24])[0]
        header = f.read(n)
    return pre, json.loads(header), n


def pack(meta: dict, tensors: list[tuple[str, str, list[int], bytes]]) -> bytes:
    """A version-3 weight file of ``tensors`` (name, dtype, shape, raw bytes), sealed."""
    table, blobs, off = [], [], 0
    for name, dtype, shape, raw in tensors:
        off = (off + 63) // 64 * 64
        table.append({"dtype": dtype, "name": name, "offset": off, "shape": shape})
        blobs.append((off, raw))
        off += len(raw)
    header = json.dumps({"meta": meta, "tensors": table}, separators=(",", ":")).encode()
    data_start = (64 + len(header) + 63) // 64 * 64
    total = data_start + off
    out = bytearray(total)
    out[0:8] = MAGIC
    out[8:12] = struct.pack("<I", 3)
    out[16:24] = struct.pack("<Q", len(header))
    out[24:32] = struct.pack("<Q", total)
    out[64:64 + len(header)] = header
    for o, raw in blobs:
        out[data_start + o:data_start + o + len(raw)] = raw
    out[32:64] = hashlib.sha256(bytes(out)).digest()  # digest bytes were zero while hashing
    return bytes(out)


def tokenizer_only(e5: Path) -> bytes:
    _, header, n = preamble_header(e5)
    data_start = (64 + n + 63) // 64 * 64
    size = {"u8": 1, "u32": 4, "f64": 8, "f32": 4, "i8": 1}
    tensors = []
    with open(e5, "rb") as f:
        for t in header["tensors"]:
            if not t["name"].startswith("tokenizer."):
                continue
            count = 1
            for d in t["shape"]:
                count *= d
            f.seek(data_start + t["offset"])
            tensors.append((t["name"], t["dtype"], t["shape"], f.read(count * size[t["dtype"]])))
    meta = {"tokenizer": header["meta"]["tokenizer"], "format": "paseka-fuzz/tokenizer-only"}
    return pack(meta, tensors)


def structured(header: bytes, data: bytes, flags: int) -> bytes:
    return bytes([flags]) + struct.pack(">H", min(len(header), 0xFFFF)) + header[:0xFFFF] + data


PARSER_TARGETS = ("toml_subset", "telegram_update", "telegram_command", "priv_decode",
                  "priv_read_line", "intake_request", "intake_check", "https_parse", "https_chunked",
                  "stash_form_open", "stash_store_records", "stash_b64", "contracts_config",
                  "contracts_env_file", "civil_tzif", "connector_custom")


def parser_seeds(repo: Path, out: Path) -> None:
    """Seeds of the parser targets; they need no model, only the repository."""
    def put(target: str, name: str, data: bytes) -> None:
        (out / target).mkdir(parents=True, exist_ok=True)
        (out / target / name).write_bytes(data)

    for path in ("docs/paseka.example.toml", "deploy/priv/priv.example.toml",
                 "deploy/canary/canary.example.toml", "deploy/litestream.toml"):
        put("toml_subset", Path(path).stem, (repo / path).read_bytes())
    put("toml_subset", "lenient", b'[prices."model-a"]\nin = 1.5\nd = 1979-05-27\nt = { a = 1 }\n'
        b"s = '''multi\nline'''\n")

    for path in sorted((repo / "crates/channels/tests/fixtures/ingress").glob("*.json")):
        put("telegram_update", path.stem, path.read_bytes())
    for i, text in enumerate(["/new", "/reset@paseka_bot", "/model --global fast", "/model —provider x y",
                              "/status", "/secret", "/secrets", "/secret_delete api_key",
                              "/feedback send 0123abcd", "/feedback no DEADBEEF00", "/insights 7",
                              "/bug the reply was cut", "  /stop now", "plain text"]):
        put("telegram_command", f"c{i}", text.encode())

    for i, line in enumerate(['{"op":"list"}', '{"op":"run","id":"status","args":["a.service"]}',
                              '{"op":"run","id":"echo"}', '{"op":"run","id":"echo","args":[]}']):
        put("priv_decode", f"d{i}", line.encode())
        put("priv_read_line", f"l{i}", b"\x00" + line.encode() + b"\n")
    put("priv_read_line", "split", b"\x02\x00\x06" + b'{"op":"list"}\nrest')
    put("priv_read_line", "long", b"\x00" + b"x" * 4095 + b"\n")

    body = b'{"a":1}'
    post = b"POST /v1/reports?x=1 HTTP/1.1\r\nHost: intake\r\nContent-Length: %d\r\n\r\n%s" % (len(body), body)
    put("intake_request", "post", b"\x00" + post)
    put("intake_request", "post-split", b"\x01\x03" + post)
    put("intake_request", "get", b"\x00GET /health HTTP/1.1\r\nHost: intake\r\n\r\n")
    for kind, contract in ((0, "c14"), (1, "c13")):
        for path in sorted((repo / "contracts/fixtures" / contract / "valid").glob("*.json")):
            if path.name.startswith(("Report.", "Batch.")):
                put("intake_check", f"{contract}-{path.stem}", bytes([kind]) + path.read_bytes())

    for i, raw in enumerate([b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nX: y\r\n\r\nhelloEXTRA",
                             b"HTTP/1.1 401 Unauthorized\r\ntransfer-encoding: chunked\r\n\r\n"
                             b"4\r\nWiki\r\n5;x=1\r\npedia\r\n0\r\n\r\n",
                             b"HTTP/1.1 204 No Content\r\n\r\n", b"HTTP/1.0 200 OK\r\n\r\nto the close"]):
        put("https_parse", f"r{i}", raw)
    # k size bytes, flags, then chunks of (kind, length, data) (fuzz_targets/https_chunked.rs).
    put("https_chunked", "two", b"\x00\x00" + b"\x00\x05hello" + b"\x01\x03abc")
    put("https_chunked", "cut-split", b"\x01\x02\x03" + b"\x00\x05hello")
    put("https_chunked", "trailer", b"\x00\x01" + b"\x00\x02ab" + b"\x07\x04X: y")

    # Odd first byte: the real sealed payload (stash_form_open) or store file
    # (stash_store_records), patched by triples of a little-endian offset and a byte to xor in;
    # even: the rest is the text.
    put("stash_form_open", "sealed", b"\x01")
    put("stash_form_open", "sealed-patched", b"\x01\x30\x00\x01")
    put("stash_form_open", "text", b'\x00{"v":1,"t":"@T","k":"@K","n":"AAAAAAAAAAAAAAAA","c":"AAAAAAAAAAAAAAAAAAAAAA"}')
    put("stash_store_records", "real", b"\x01")
    put("stash_store_records", "real-patched", b"\x01\x40\x00\x01")
    put("stash_store_records", "text", b'\x00{"v":1,"secrets":[{"name":"fuzz_key","comment":"","updated":1,'
        b'"nonce":"AAAAAAAAAAAAAAAA","ct":"AAAAAAAAAAAAAAAAAAAAAA"}]}')
    for i, text in enumerate([b"", b"QUJD", b"AQID_-8", b"A", b"AA==", bytes(range(256))]):
        put("stash_b64", f"b{i}", text)

    put("contracts_config", "example", (repo / "docs/paseka.example.toml").read_bytes())
    put("contracts_config", "small", b'[engine]\nlanguage = "ru"\n\n[inbox]\ndeliver = true\n')
    put("contracts_env_file", "env", b'\xef\xbb\xbf# comment\nexport A=1\nB = "x \\" y"\nC=\'z\'\r\n\nD\n=E\n')
    # The runner's tzdata: fixed and DST zones, a 30-minute DST shift, a 45-minute offset.
    for name in ("UTC", "Europe/Kyiv", "America/New_York", "Australia/Lord_Howe", "Asia/Kathmandu"):
        zone = Path("/usr/share/zoneinfo") / name
        if zone.is_file():
            put("civil_tzif", name.replace("/", "-"), zone.read_bytes())
    # First byte: 1 mcp, 2 the least recipe, 4 * (limit - 1) (fuzz_targets/connector_custom.rs).
    rows = ('{"rows":[{"n":"m1","t":"one","c":1,"w":"ann","a":1.5,"k":"text/plain","b":"b25l"},'
            '{"n":2,"t":"","c":"x","w":null,"a":null,"k":"text/html","b":""}]}')
    for name, first in (("cli", 4 * 63), ("cli-cut", 0), ("cli-least", 2 + 4)):
        put("connector_custom", name, bytes([first]) + rows.encode())
    put("connector_custom", "mcp", bytes([1 + 8]) + b'{"structuredContent":%s}' % rows.encode())
    put("connector_custom", "mcp-text", bytes([1 + 2 + 8])
        + json.dumps({"content": [{"type": "text", "text": rows}]}).encode())
    put("connector_custom", "mcp-error", b'\x01{"isError":true,"structuredContent":'
        b'{"code":"auth_failed","message":"no"}}')


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--repo", type=Path, required=True)
    ap.add_argument("--e5", type=Path, required=True)
    ap.add_argument("--bge", type=Path)
    ap.add_argument("--texts", type=Path, required=True)
    ap.add_argument("--helper", required=True)
    ap.add_argument("--out", type=Path, required=True)
    a = ap.parse_args()
    # garden_encoder.py runs with ci/ as its directory: every path absolute.
    a.repo, a.e5, a.texts, a.out = a.repo.resolve(), a.e5.resolve(), a.texts.resolve(), a.out.resolve()
    a.bge = a.bge.resolve() if a.bge else None
    a.helper = str(Path(a.helper).resolve())
    out = a.out
    for t in ("weight_file_raw", "weight_file_structured", "verify_file", "tokenizer_encode",
              "tokenizer_section", "canonical_seal", "pipe_helper_side", "pipe_daemon_side",
              "encoder_crafted") + PARSER_TARGETS:
        (out / t).mkdir(parents=True, exist_ok=True)
    parser_seeds(a.repo, out)

    # The tiny model of the garden-encoder CI job, converted and verified by the real helper.
    tiny_dir = out / "tiny"
    subprocess.run([sys.executable, str(a.repo / "ci" / "garden_encoder.py"), "model",
                    str(tiny_dir), a.helper], check=True, cwd=a.repo / "ci")
    tiny = (tiny_dir / "model" / "model.paseka-infer").read_bytes()
    (out / "weight_file_raw" / "tiny").write_bytes(tiny)
    n = struct.unpack("<Q", tiny[16:24])[0]
    t_header = tiny[64:64 + n]
    t_data = tiny[(64 + n + 63) // 64 * 64:]
    for flags in (2, 6):  # version 3, unsealed and sealed
        (out / "weight_file_structured" / f"tiny-{flags}").write_bytes(structured(t_header, t_data, flags))
        (out / "verify_file" / f"tiny-{flags & 4 and 1}").write_bytes(structured(t_header, t_data, 1 if flags & 4 else 0))

    for name, path in (("e5", a.e5), ("bge", a.bge)):
        if path is None:
            continue
        pre, header, n = preamble_header(path)
        raw_header = json.dumps(header, separators=(",", ":")).encode()
        (out / "weight_file_raw" / f"{name}.head").write_bytes(pre + raw_header)
        (out / "weight_file_structured" / f"{name}.head").write_bytes(structured(raw_header, b"", 2))

    tok = tokenizer_only(a.e5)
    (out / "tokenizer-only.uiw").write_bytes(tok)
    for i, patch in enumerate([b"", struct.pack("<IB", 0, 0xFF), struct.pack("<IB", 177_000, 0)]):
        (out / "tokenizer_section" / f"p{i}").write_bytes(patch + "passage: Привет".encode())

    texts = [json.loads(l) for l in open(a.texts, encoding="utf-8")]
    for i, t in enumerate(texts[::16]):
        (out / "tokenizer_encode" / f"syn-{i}").write_bytes(t.encode())
    edge = ["", " ", "\u0000", "á", "ﬁ", "Ⅻ", "﻿", "x" * 5000, "ё" * 3000, "😄" * 600,
            "​‌‍", "퟿", "query: \t\n"]
    for i, t in enumerate(edge):
        (out / "tokenizer_encode" / f"edge-{i}").write_bytes(t.encode("utf-8", "surrogatepass"))
    (out / "tokenizer_encode" / "invalid-utf8").write_bytes(b"\xff\xfe\xc3(\xe2\x82")

    # encoder_crafted: 12 config bytes (fuzz/src/lib.rs, crafted_model), then the blob bytes.
    # Width 8, 2 heads, FFN 16, one layer, 14 ids, 10 positions, one token type, eps 1e-12,
    # block 4; blobs of small finite floats (0x3c233c23 ~ 0.01) and int8 35 and 60.
    for name, flags, eps, fill in (("mean", 0, 0, b"\x23\x3c"), ("cls-xlmr", 3, 1, b"\x3c\x23"),
                                   ("zero-ffn", 0, 0, b"\x23\x3c"), ("nan", 0, 0, b"\xff\xff\xc0\x7f")):
        ffn = 0 if name == "zero-ffn" else 16
        cfg = bytes([flags, 8, 2, ffn, 1, 2, 10, 1, 1, eps, 4, 0])
        (out / "encoder_crafted" / name).write_bytes(cfg + fill * 32)

    (out / "canonical_seal" / "a").write_bytes(bytes([7]) + bytes(range(7)) + tiny[:200])

    q = json.dumps({"kind": "query", "texts": ["кофе"]})
    p = json.dumps({"kind": "passage", "texts": ["a", "b"]})
    ql = json.dumps({"kind": "query", "texts": ["x"], "id": 1})
    pl = json.dumps({"kind": "passage", "texts": ["y"], "id": 2})
    (out / "pipe_helper_side" / "old").write_bytes(f"{q}\n{p}\n".encode())
    (out / "pipe_helper_side" / "lanes").write_bytes(f"{pl}\n{ql}\n{{bad\n".encode())

    ready = json.dumps({"name": "fuzz", "model_sha256": "a" * 64, "tokenizer_sha256": "a" * 64,
                        "dim": 2})
    vec = struct.pack("<2f", 0.6, 0.8)
    # Lanes: the daemon numbers its calls from 1 (query first here, then the passage).
    lanes = (json.dumps(json.loads(ready) | {"lanes": 2}) + "\n").encode()
    lanes += (json.dumps({"count": 1, "dim": 2, "id": 1}) + "\n").encode() + vec
    lanes += (json.dumps({"count": 2, "dim": 2, "id": 2}) + "\n").encode() + vec + vec
    (out / "pipe_daemon_side" / "lanes").write_bytes(lanes)
    old = (ready + "\n").encode() + (json.dumps({"count": 1, "dim": 2}) + "\n").encode() + vec
    old += (json.dumps({"count": 2, "dim": 2}) + "\n").encode() + vec + vec
    (out / "pipe_daemon_side" / "old").write_bytes(old)
    (out / "pipe_daemon_side" / "refuse").write_bytes(
        (json.dumps({"error": "model file corrupted: x", "class": "corrupted"}) + "\n").encode())
    print("seeds in", out, {d: len(os.listdir(out / d)) for d in os.listdir(out) if (out / d).is_dir()})
    return 0


if __name__ == "__main__":
    sys.exit(main())
