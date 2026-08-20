"""Slice 2C probe, part 1: independently re-implement the frozen payload codec
in Python and check it against the Rust golden values.

If this matches, the byte-layout arithmetic used in the PLAN (sizing, overhead,
BLOB-vs-file argument) rests on a verified reading of the frozen format, not on
a guess.
"""
import hashlib
import struct

PASS = FAIL = 0


def check(label, got, want):
    global PASS, FAIL
    if got == want:
        PASS += 1
        print(f"  PASS  {label}")
    else:
        FAIL += 1
        print(f"  FAIL  {label}\n        got  {got!r}\n        want {want!r}")


DOMAIN_TAG = b"HAREMCORE/EMB_PAYLOAD/v1\x00"
LAYOUT_VERSION = 1
ELEMENT_TYPE_F32 = 1

FROZEN_CONTRACT_ID = "c2c428fc63baf7d5b62d106feb433fae79266c88262c190d6935cb0202b12417"
CONTENT_SHA256 = bytes([
    0x2c, 0x24, 0x63, 0x44, 0x62, 0x11, 0x60, 0x43, 0xdb, 0xee, 0xb6, 0x88, 0x45, 0x08, 0x9e,
    0xec, 0x6c, 0xb3, 0xe1, 0xf2, 0x17, 0xa3, 0x86, 0x5f, 0xae, 0x18, 0x90, 0x41, 0x42, 0x44,
    0xfc, 0xd9,
])
REVISION_ID = "rev-0001"


def put_str(buf, s):
    b = s.encode("utf-8")
    buf += struct.pack(">I", len(b))
    buf += b


def encode_payload(contract_id, revision_id, content_sha256, dimension, vector):
    assert len(vector) == dimension
    body = bytearray()
    body += DOMAIN_TAG
    body += struct.pack(">H", LAYOUT_VERSION)
    put_str(body, contract_id)
    put_str(body, revision_id)
    body += content_sha256
    body += struct.pack(">I", dimension)
    body += struct.pack(">H", ELEMENT_TYPE_F32)
    body += struct.pack(">I", len(vector))
    for x in vector:
        body += struct.pack(">f", x)
    body += hashlib.sha256(bytes(body)).digest()
    return bytes(body)


print("=== 1. golden dim4 (Rust: len 197) ===")
b4 = encode_payload(FROZEN_CONTRACT_ID, REVISION_ID, CONTENT_SHA256, 4,
                    [1.0, 0.0, 0.0, 0.0])
check("dim4 length", len(b4), 197)
check("dim4 sha256", hashlib.sha256(b4).hexdigest(),
      "9afcfdc76c52000614ee59c5cc61eca70cb91d7a819c64ec3502b63a03d1f6eb")

print("=== 2. golden dim384 (Rust: len 1717) ===")
val = struct.unpack(">f", struct.pack(">I", 0x3d5105ec))[0]
b384 = encode_payload(FROZEN_CONTRACT_ID, REVISION_ID, CONTENT_SHA256, 384,
                      [val] * 384)
check("dim384 length", len(b384), 1717)
check("dim384 sha256", hashlib.sha256(b384).hexdigest(),
      "4ff29edfb37ba51d8e99911ddba7a5438e2ca36828ad9bf1d0a02294b17c5526")

print("=== 3. the PLAN's size formula  173 + L + 4*dim ===")
L = len(REVISION_ID)
for dim, want in ((4, 197), (384, 1717)):
    check(f"formula at dim={dim}", 173 + L + 4 * dim, want)

print("=== 4. non-vector overhead, used in the BLOB-vs-file argument ===")
overhead = 173 + L
check("overhead bytes", overhead, len(b384) - 4 * 384)
pct = overhead / len(b384) * 100
print(f"  note  dim384 payload = {len(b384)} B, overhead {overhead} B = {pct:.1f}%")
check("overhead under 11% at dim384", pct < 11.0, True)
print(f"  note  a 4 KiB SQLite page holds {4096 // len(b384)} such payload(s) "
      f"-> {len(b384)} B row content overflows once metadata is added")

print("=== 5. checksum covers ALL preceding bytes, and not itself ===")
check("checksum == sha256(body)", b384[-32:],
      hashlib.sha256(b384[:-32]).digest())
tampered = bytearray(b384)
tampered[100] ^= 0x01
check("a 1-bit flip breaks the checksum",
      hashlib.sha256(bytes(tampered[:-32])).digest() == bytes(tampered[-32:]),
      False)

print("=== 6. content-addressing premise: identity is INSIDE the payload ===")
# The PLAN relies on an orphan being re-associable from its own bytes.
for field, raw in (("contract_id", FROZEN_CONTRACT_ID.encode()),
                   ("revision_id", REVISION_ID.encode()),
                   ("content_sha256", CONTENT_SHA256)):
    check(f"{field} is embedded in the payload", raw in b384, True)

print(f"\nRESULT: {PASS} passed, {FAIL} failed")
raise SystemExit(1 if FAIL else 0)
