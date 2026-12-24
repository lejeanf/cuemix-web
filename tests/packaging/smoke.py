import base64
import ctypes
import json
import os
import socket
import struct
import sys
import time
import urllib.error
import urllib.request

HOST = "127.0.0.1"
PORT = 8080
BASE = f"http://{HOST}:{PORT}"

def fetch(path, data=None, headers=None):
    request = urllib.request.Request(BASE + path, data=data, headers=headers or {})
    with urllib.request.urlopen(request, timeout=5) as response:
        return json.loads(response.read() or b"null")

def post(path, headers):
    request = urllib.request.Request(BASE + path, data=b"", headers=headers, method="POST")
    try:
        with urllib.request.urlopen(request, timeout=5) as response:
            response.read()
    except urllib.error.HTTPError as error:
        raise SystemExit(f"{path}: {error.code} {error.read().decode(errors='replace')}")

def presets():
    return fetch("/api/v1/summary")["presets"]

def wait_for(condition, seconds=20):
    deadline = time.monotonic() + seconds
    while True:
        try:
            if condition():
                return True
        except OSError:
            pass
        if time.monotonic() > deadline:
            return False
        time.sleep(0.25)

def send(command):
    with socket.create_connection((HOST, PORT), timeout=5) as sock:
        key = base64.b64encode(os.urandom(16)).decode()
        sock.sendall(
            (
                f"GET /ws HTTP/1.1\r\nHost: {HOST}:{PORT}\r\nUpgrade: websocket\r\n"
                f"Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
            ).encode()
        )
        if b" 101 " not in sock.recv(4096).split(b"\r\n")[0]:
            raise SystemExit("websocket upgrade refused")
        payload = json.dumps(command).encode()
        mask = os.urandom(4)
        masked = bytes(byte ^ mask[i % 4] for i, byte in enumerate(payload))
        sock.sendall(bytes([0x81, 0x80 | len(payload)]) + mask + masked)
        sock.settimeout(0.25)
        deadline = time.monotonic() + 3
        while time.monotonic() < deadline:
            try:
                if not sock.recv(65536):
                    break
            except TimeoutError:
                pass

def watch(directory):
    libc = ctypes.CDLL(None, use_errno=True)
    events = {0x80: "moved", 0x100: "created"}
    queue = libc.inotify_init()
    if queue < 0 or libc.inotify_add_watch(queue, directory.encode(), sum(events)) < 0:
        raise SystemExit(f"cannot watch {directory}")
    print("ready", flush=True)
    while True:
        data = os.read(queue, 65536)
        offset = 0
        while offset < len(data):
            _, mask, _, length = struct.unpack_from("iIII", data, offset)
            name = data[offset + 16 : offset + 16 + length].rstrip(b"\0").decode()
            offset += 16 + length
            for bit, kind in events.items():
                if mask & bit:
                    print(kind, name, flush=True)

def main():
    action = sys.argv[1]
    if action == "watch":
        watch(sys.argv[2])
    if action == "up":
        ok = wait_for(lambda: fetch("/api/health")["status"] == "ok")
    elif action == "save":
        name = sys.argv[2]
        if not wait_for(lambda: fetch("/api/health")["status"] == "ok"):
            raise SystemExit("the server does not answer")
        if name in presets():
            raise SystemExit(f"preset {name} exists before it was saved")
        send({"cmd": "save_preset", "name": name})
        ok = wait_for(lambda: name in presets(), 5)
    elif action == "has":
        name = sys.argv[2]
        ok = wait_for(lambda: name in presets())
    elif action == "no-updates":
        ok = wait_for(lambda: fetch("/api/update")["enabled"] is False)
    elif action in ("check-now", "install"):
        headers = {"X-Cuemix-Update": "1"}
        if action == "check-now":
            ok = wait_for(lambda: fetch("/api/update")["check_now"])
            path = "/api/update/check"
        else:
            ok = wait_for(lambda: fetch("/api/update")["enabled"])
            path = "/api/update"
        if ok:
            post(path, headers)
    else:
        raise SystemExit(f"unknown action {action}")
    sys.exit(0 if ok else 1)

if __name__ == "__main__":
    main()
