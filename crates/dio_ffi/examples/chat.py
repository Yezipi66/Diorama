"""Minimal host in Python (ctypes): start a conversation, say one line, print events.

    python3 chat.py <path to libdiorama.so|diorama.dll> <cards_dir> <user_id> <char_id> [store.db]

Model endpoints come from the "settings" object (the same DIORAMA_* keys as env.conf).
"""
import ctypes, json, os, sys

lib = ctypes.CDLL(sys.argv[1])
lib.dio_version.restype = ctypes.c_char_p
lib.dio_engine_start.restype = ctypes.c_void_p
lib.dio_engine_start.argtypes = [ctypes.c_char_p, ctypes.POINTER(ctypes.c_void_p)]
lib.dio_engine_send.restype = ctypes.c_void_p
lib.dio_engine_send.argtypes = [ctypes.c_void_p, ctypes.c_char_p]
lib.dio_engine_poll.restype = ctypes.c_void_p
lib.dio_engine_poll.argtypes = [ctypes.c_void_p, ctypes.c_uint32]
lib.dio_engine_free.argtypes = [ctypes.c_void_p]
lib.dio_string_free.argtypes = [ctypes.c_void_p]


def take(ptr):
    if not ptr:
        return None
    text = ctypes.cast(ptr, ctypes.c_char_p).value.decode()
    lib.dio_string_free(ptr)
    return json.loads(text)


request = {
    "protocol": 0,
    "cards_dir": sys.argv[2],
    "user": sys.argv[3],
    "characters": [sys.argv[4]],
    "store": sys.argv[5] if len(sys.argv) > 5 else None,
    "settings": {k: v for k, v in os.environ.items() if k.startswith("DIORAMA_")},
}
err = ctypes.c_void_p()
engine = lib.dio_engine_start(json.dumps(request).encode(), ctypes.byref(err))
if not engine:
    sys.exit(take(err.value))
print("diorama", lib.dio_version().decode())
print(take(lib.dio_engine_send(engine, json.dumps({"type": "say", "text": "你好"}).encode())))
while True:
    event = take(lib.dio_engine_poll(engine, 120000))
    if event is None:
        break
    print(event)
    if event["type"] == "busy" and not event["busy"]:
        take(lib.dio_engine_send(engine, b'{"type":"end_input"}'))
    if event["type"] == "ended":
        break
lib.dio_engine_free(engine)
