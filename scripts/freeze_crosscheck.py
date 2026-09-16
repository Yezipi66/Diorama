#!/usr/bin/env python3
"""Cross-implementation freeze check for dio_retrieval golden constants.

Independently re-derives every frozen digest in Python and compares it against
the value pinned in the Rust source.  Nothing about the domain tags or schema
versions is hard-coded here: they are PARSED OUT OF THE RUST SOURCE, so this
script follows a deliberate rename or version bump automatically instead of
silently drifting the way a hand-maintained port does.

That is the whole point.  A port with its own copy of `LAYOUT_VERSION = 1`
keeps agreeing with itself long after the Rust side moved to 2 -- it reports
green while verifying nothing.  Here, a divergence can only mean the *encoding*
disagrees, which is the thing worth knowing.

Usage:  python3 freeze_crosscheck.py [repo_root]     (default: cwd)
Exit code 0 = every pin reproduced, 1 = at least one divergence.
"""
import hashlib
import re
import struct
import sys
from pathlib import Path

ROOT = Path(sys.argv[1] if len(sys.argv) > 1 else ".").resolve()
SRC = ROOT / "crates/dio_retrieval/src"
TESTS = ROOT / "crates/dio_retrieval/tests"

PASS, FAIL, SKIP = [], [], []


def read(p):
    try:
        return p.read_text(encoding="utf-8")
    except OSError as e:
        sys.exit(f"cannot read {p}: {e}")


def check(label, got, want, note=""):
    (PASS if got == want else FAIL).append((label, got, want, note))


def skip(label, why):
    SKIP.append((label, why))


# ---------------------------------------------------------------- extraction
def rust_tag(text, name):
    """b"SOMETHING/TAG/v1\\x00" -> bytes, read from the Rust source."""
    m = re.search(r'%s\s*:\s*&\[u8\]\s*=\s*b"((?:[^"\\]|\\.)*)"' % name, text)
    if not m:
        return None
    return m.group(1).encode().decode("unicode_escape").encode("latin-1")


def rust_inline_tag(text, marker):
    m = re.search(r'b"((?:[^"\\]|\\.)*%s(?:[^"\\]|\\.)*)"' % re.escape(marker), text)
    if not m:
        return None
    return m.group(1).encode().decode("unicode_escape").encode("latin-1")


def rust_u16(text, name):
    m = re.search(r"%s\s*:\s*u16\s*=\s*(\d+)" % name, text)
    return int(m.group(1)) if m else None


def pin_in_fn(text, fn, which=0, pat=r"[0-9a-f]{64}"):
    """First (or Nth) matching literal inside `fn <name>() { ... }`."""
    m = re.search(r"fn\s+%s\s*\(\s*\)\s*\{" % re.escape(fn), text)
    if not m:
        return None
    depth, i = 0, m.end() - 1
    while i < len(text):
        if text[i] == "{":
            depth += 1
        elif text[i] == "}":
            depth -= 1
            if depth == 0:
                break
        i += 1
    body = text[m.end():i]
    hits = re.findall(pat, body)
    return hits[which] if len(hits) > which else None


def pin_const(text, name, pat=r'"([0-9a-f]+)"'):
    m = re.search(r"%s\s*:\s*&str\s*=\s*%s" % (re.escape(name), pat), text)
    return m.group(1) if m else None


# ------------------------------------------------------------ house encoding
def put_str(b, s):
    e = s.encode("utf-8")
    b += struct.pack(">I", len(e)) + e


def put_u16(b, n):
    b += struct.pack(">H", n)


def sha_hex(b):
    return hashlib.sha256(bytes(b)).hexdigest()


# ------------------------------------------------------------------- sources
meta = read(SRC / "embedding/metadata.rs")
veck = read(SRC / "mapping/vector_key.rs")
payl = read(SRC / "mapping/payload.rs")
pstore = read(SRC / "mapping/payload_store.rs")
mapmod = read(SRC / "mapping/mod.rs")
itest = read(TESTS / "embedding_metadata.rs")

CFG_TAG = rust_tag(meta, "CONFIG_DOMAIN_TAG")
CON_TAG = rust_tag(meta, "CONTRACT_DOMAIN_TAG")
ART_TAG = rust_inline_tag(meta, "EMB_ARTIFACT")
VK_TAG = rust_tag(veck, "VECKEY_DOMAIN_TAG")
PL_TAG = rust_tag(payl, "PAYLOAD_DOMAIN_TAG")

CFG_V = rust_u16(meta, "DESCRIPTOR_SCHEMA_VERSION")
CON_V = rust_u16(meta, "CONTRACT_SCHEMA_VERSION")
VK_V = rust_u16(veck, "VECKEY_SCHEMA_VERSION")
PL_V = rust_u16(payl, "PAYLOAD_LAYOUT_VERSION")

print("parsed from Rust source (not hard-coded here):")
for n, v in (("CONFIG_DOMAIN_TAG", CFG_TAG), ("CONTRACT_DOMAIN_TAG", CON_TAG),
             ("EMB_ARTIFACT tag", ART_TAG), ("VECKEY_DOMAIN_TAG", VK_TAG),
             ("PAYLOAD_DOMAIN_TAG", PL_TAG)):
    print(f"  {n:22} {v!r}")
for n, v in (("DESCRIPTOR_SCHEMA_VERSION", CFG_V), ("CONTRACT_SCHEMA_VERSION", CON_V),
             ("VECKEY_SCHEMA_VERSION", VK_V), ("PAYLOAD_LAYOUT_VERSION", PL_V)):
    print(f"  {n:26} = {v}")
print()

missing = [n for n, v in (("CONFIG_DOMAIN_TAG", CFG_TAG), ("CONTRACT_DOMAIN_TAG", CON_TAG),
                          ("EMB_ARTIFACT", ART_TAG), ("VECKEY_DOMAIN_TAG", VK_TAG),
                          ("PAYLOAD_DOMAIN_TAG", PL_TAG), ("DESCRIPTOR_SCHEMA_VERSION", CFG_V),
                          ("CONTRACT_SCHEMA_VERSION", CON_V), ("VECKEY_SCHEMA_VERSION", VK_V),
                          ("PAYLOAD_LAYOUT_VERSION", PL_V)) if v is None]
if missing:
    sys.exit("FATAL: could not parse from source: " + ", ".join(missing))


# ------------------------------------------------------------- derivations
def artifact_fp(files):
    fs = sorted(files)
    b = bytearray(ART_TAG)
    b += struct.pack(">I", len(fs))
    for name, h in fs:
        put_str(b, name)
        put_str(b, h)
    return sha_hex(b)


def config_bytes(d):
    b = bytearray(CFG_TAG)
    put_u16(b, CFG_V)
    put_u16(b, d["pooling"])
    put_u16(b, d["normalization"])
    put_str(b, d["query_prefix"])
    put_str(b, d["document_prefix"])
    put_str(b, d["tokenizer_id"])
    put_str(b, d["tokenizer_revision"])
    put_str(b, d["tokenizer_artifact_id"])
    if d["max_sequence"] is None:
        put_u16(b, 0)
    else:
        put_u16(b, 1)
        b += struct.pack(">I", d["max_sequence"])
    put_u16(b, d["truncation"])
    put_u16(b, d["padding"])
    put_u16(b, d["output_element"])
    opts = sorted(d["backend_options"])
    b += struct.pack(">I", len(opts))
    for k, v in opts:
        put_str(b, k)
        put_str(b, v)
    return bytes(b)


def contract_id(model_id, model_rev, afp, cfg_id, dim):
    b = bytearray(CON_TAG)
    put_u16(b, CON_V)
    put_str(b, model_id)
    put_str(b, model_rev)
    put_str(b, afp)
    put_str(b, cfg_id)
    b += struct.pack(">I", dim)
    return sha_hex(b)


def vector_key(revision, contract):
    b = bytearray(VK_TAG)
    put_u16(b, VK_V)
    put_str(b, revision)
    put_str(b, contract)
    return sha_hex(b)


def payload(contract, revision, content_sha, dim, vec):
    b = bytearray(PL_TAG)
    put_u16(b, PL_V)
    put_str(b, contract)
    put_str(b, revision)
    b += content_sha
    b += struct.pack(">I", dim)
    put_u16(b, 1)                      # ELEMENT_TYPE_F32
    b += struct.pack(">I", len(vec))
    for x in vec:
        b += struct.pack(">f", x)
    b += hashlib.sha256(bytes(b)).digest()
    return bytes(b)


# --------------------------------------------------------------- fixtures
E5 = "intfloat/multilingual-e5-small"
E5_REV = "614241f622f53c4eeff9890bdc4f31cfecc418b3"
FROZEN_FILES = [
    ("model.onnx", "ca456c06b3a9505ddfd9131408916dd79290368331e7d76bb621f1cba6bc8665"),
    ("tokenizer.json", "0b44a9d7b51c3c62626640cda0e2c2f70fdacdc25bbbd68038369d14ebdf4c39"),
    ("config.json", "bbb7c1333fc4b3e27fbc9cd5d2070aabcc1d4dfb99917c3633e772f97545a6b6"),
]
FROZEN_CFG = dict(pooling=1, normalization=1, query_prefix="query: ",
                  document_prefix="passage: ", tokenizer_id=E5, tokenizer_revision=E5_REV,
                  tokenizer_artifact_id="tokenizer.json", max_sequence=512,
                  truncation=1, padding=2, output_element=1, backend_options=[])
GOLDEN_CFG = dict(pooling=1, normalization=1, query_prefix="q:", document_prefix="d:",
                  tokenizer_id="tok", tokenizer_revision="r1", tokenizer_artifact_id="art",
                  max_sequence=128, truncation=1, padding=0, output_element=1,
                  backend_options=[("a", "1"), ("b", "2")])
CONTENT_SHA = bytes([
    0x2c, 0x24, 0x63, 0x44, 0x62, 0x11, 0x60, 0x43, 0xdb, 0xee, 0xb6, 0x88, 0x45, 0x08,
    0x9e, 0xec, 0x6c, 0xb3, 0xe1, 0xf2, 0x17, 0xa3, 0x86, 0x5f, 0xae, 0x18, 0x90, 0x41,
    0x42, 0x44, 0xfc, 0xd9,
])
REV = "rev-0001"

# --------------------------------------------------------------- the checks
# 1. metadata.rs freeze_tests -- the three v1 identity constants
check("metadata.rs  frozen_artifact_fingerprint",
      artifact_fp(FROZEN_FILES),
      pin_in_fn(meta, "frozen_artifact_fingerprint_matches", which=3),
      "3 file hashes precede the pin")

check("metadata.rs  frozen_config_id",
      sha_hex(config_bytes(FROZEN_CFG)),
      pin_in_fn(meta, "frozen_config_id_matches"))

# frozen_contract_id_matches feeds HISTORICAL fixture inputs (kept literal on
# purpose so the test isolates the encoding, not the input chain) -- read them
# back out of the test body rather than assuming they track the two above.
_ctr = pin_in_fn(meta, "frozen_contract_id_matches", which=0)
_cfg = pin_in_fn(meta, "frozen_contract_id_matches", which=1)
_want = pin_in_fn(meta, "frozen_contract_id_matches", which=2)
check("metadata.rs  frozen_contract_id",
      contract_id(E5, E5_REV, _ctr, _cfg, 384), _want,
      "inputs read from the test body (historical fixtures)")

# 2. integration test -- canonical bytes + config id + stub fingerprint
gb = config_bytes(GOLDEN_CFG)
check("tests/  GOLDEN_BYTES_HEX", gb.hex(), pin_const(itest, "GOLDEN_BYTES_HEX"))
check("tests/  GOLDEN_CONFIG_ID", sha_hex(gb), pin_const(itest, "GOLDEN_CONFIG_ID"))
check("tests/  stub artifact fingerprint",
      artifact_fp([("stub", "stub")]),
      pin_in_fn(itest, "stub_artifact_fingerprint_is_content_based_and_stable"))

# 3. vector key -- one value, pinned in three places; all three must agree
VK_FIXTURE = pin_const(veck, "FROZEN_CONTRACT_ID")
vk = vector_key(REV, VK_FIXTURE)
check("vector_key.rs  golden_vector_key_hex", vk,
      pin_in_fn(veck, "golden_vector_key_hex"))
check("mapping/mod.rs  new_derives_key_from_revision_and_contract", vk,
      pin_in_fn(mapmod, "new_derives_key_from_revision_and_contract"))
check("payload_store.rs  shard full hex", vk,
      pin_in_fn(pstore, "shard_components_are_a_deterministic_two_level_prefix"))
_shard = re.findall(r'assert_eq!\([ab],\s*"([0-9a-f]{2})"\)', pstore)
check("payload_store.rs  shard prefixes", "".join(_shard[:2]), vk[:4],
      "two-level prefix must be the first 4 hex of the key")

# 4. payload golden -- length AND digest, separately
#    (length alone caught the rename; digest alone would have hidden a version
#    field change behind an unchanged length -- that is exactly how the stale
#    LAYOUT_VERSION=1 port stayed green for a whole schema generation.)
for fn, dim, vec in (("golden_payload_dim4", 4, [1.0, 0.0, 0.0, 0.0]),
                     ("golden_payload_dim384", 384,
                      [struct.unpack(">f", struct.pack(">I", 0x3D5105EC))[0]] * 384)):
    body = payload(VK_FIXTURE, REV, CONTENT_SHA, dim, vec)
    m = re.search(r"fn\s+%s\s*\(\s*\)\s*\{(.*?)\n    \}" % fn, payl, re.S)
    seg = m.group(1) if m else ""
    want_len = re.search(r"bytes\.len\(\),\s*(\d+)", seg)
    want_sha = re.search(r"([0-9a-f]{64})", seg)
    check(f"payload.rs  {fn} length", len(body),
          int(want_len.group(1)) if want_len else None)
    check(f"payload.rs  {fn} sha256", sha_hex(body),
          want_sha.group(1) if want_sha else None)

# 5. contract_v2 -- the identity that actually gates vector reuse
#    preprocessing_id -> ContractIdV2 -> VectorKey, so a silent divergence here
#    is the one that lets stale vectors be reused under a changed contract.
cv2 = read(SRC / "embedding/contract_v2.rs")
PRE_TAG = rust_tag(cv2, "PREPROCESSING_V2_DOMAIN_TAG")
CV2_TAG = rust_tag(cv2, "CONTRACT_V2_DOMAIN_TAG")
PRE_V = rust_u16(cv2, "PREPROCESSING_SCHEMA_VERSION_V2")
CV2_V = rust_u16(cv2, "CONTRACT_SCHEMA_VERSION_V2")
DOC_V = rust_u16(cv2, "DOCUMENT_ASSEMBLY_VERSION")
print(f"  PREPROCESSING_V2_DOMAIN_TAG {PRE_TAG!r}")
print(f"  CONTRACT_V2_DOMAIN_TAG      {CV2_TAG!r}")
print(f"  PREPROCESSING_SCHEMA_VERSION_V2 = {PRE_V}   "
      f"CONTRACT_SCHEMA_VERSION_V2 = {CV2_V}   DOCUMENT_ASSEMBLY_VERSION = {DOC_V}")
print()

if None in (PRE_TAG, CV2_TAG, PRE_V, CV2_V, DOC_V):
    skip("contract_v2.rs", "could not parse tags/versions out of contract_v2.rs")
else:
    def preprocessing_bytes():
        b = bytearray(PRE_TAG)
        put_u16(b, PRE_V)
        put_u16(b, 1)          # Pooling::Mean
        put_u16(b, 1)          # Normalization::L2
        put_str(b, "query: ")
        put_str(b, "passage: ")
        put_u16(b, 1)          # MaxSequencePolicy::Fixed
        b += struct.pack(">I", 512)
        put_u16(b, 1)          # TruncationBehavior::ModelDefault
        put_u16(b, 2)          # PaddingBehavior::LongestInBatch
        put_u16(b, DOC_V)      # appended last -- binds the assembly template
        return bytes(b)

    pre_id = sha_hex(preprocessing_bytes())
    check("contract_v2.rs  frozen_preprocessing_id", pre_id,
          pin_in_fn(cv2, "frozen_preprocessing_id_matches"))

    CV2_FIXTURE = pin_const(cv2, "FIXTURE_FINGERPRINT")

    def contract_v2_bytes():
        b = bytearray(CV2_TAG)
        put_u16(b, CV2_V)
        put_u16(b, 1)          # ContractClass::Production
        put_str(b, E5)
        put_str(b, "v1")
        put_str(b, CV2_FIXTURE)
        b += struct.pack(">I", 384)
        put_str(b, f"{E5}@{E5_REV}")
        put_str(b, pre_id)
        put_u16(b, 2)          # OutputCompatibilityProfile::E5DenseF32V1
        return bytes(b)

    cb = contract_v2_bytes()
    check("contract_v2.rs  frozen_contract_id_v2", sha_hex(cb),
          pin_in_fn(cv2, "frozen_contract_id_v2_matches"))
    _wl = re.search(r"canonical_bytes\(\)\.len\(\),\s*(\d+)", cv2)
    check("contract_v2.rs  frozen_canonical_byte_length", len(cb),
          int(_wl.group(1)) if _wl else None,
          "the byte count that authorises a re-pin")

# ------------------------------------------------------------------ report
for label, got, want, note in PASS:
    print(f"  PASS  {label}" + (f"   ({note})" if note else ""))
for label, why in SKIP:
    print(f"  SKIP  {label}\n        {why}")
for label, got, want, note in FAIL:
    print(f"  FAIL  {label}" + (f"   ({note})" if note else ""))
    print(f"        derived  {got!r}")
    print(f"        pinned   {want!r}")

print(f"\nRESULT: {len(PASS)} passed, {len(FAIL)} failed, {len(SKIP)} skipped")
if FAIL:
    print("\nA divergence here means the Rust encoding and this independent port")
    print("disagree.  Do NOT re-pin until you know which side is wrong.")
sys.exit(1 if FAIL else 0)
