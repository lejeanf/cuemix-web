import http.server
import json
import pathlib
import ssl
import sys
import threading

ROOT = pathlib.Path("/srv/github")
API = "/repos/lejeanf/cuemix-web/releases"
DOWNLOAD = "/lejeanf/cuemix-web/releases/download/"
LATEST = "/lejeanf/cuemix-web/releases/latest/download/"

def latest():
    return (ROOT / "latest").read_text().strip()

def release(tag):
    return {
        "tag_name": tag,
        "draft": False,
        "prerelease": "-" in tag,
        "published_at": "2026-12-22T00:00:00Z",
    }

class GitHub(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def reply(self, body):
        self.send_response(200 if body is not None else 404)
        self.send_header("Content-Length", str(len(body or b"")))
        self.end_headers()
        self.wfile.write(body or b"")

    def do_GET(self):
        path, _, query = self.path.partition("?")
        body = None
        if path == f"{API}/latest" and latest():
            body = json.dumps(release(latest()), indent=2).encode()
        elif path.startswith(f"{API}/tags/"):
            tag = path.rsplit("/", 1)[1]
            if (ROOT / "download" / tag).is_dir():
                body = json.dumps(release(tag), indent=2).encode()
        elif path == API:
            listed = ROOT / "list"
            if listed.is_file():
                tags = listed.read_text().split()
            else:
                tags = [latest()] + sorted(p.name for p in (ROOT / "download").iterdir() if p.name != latest())
            body = json.dumps([release(t) for t in tags], indent=2).encode()
        elif path.startswith((DOWNLOAD, LATEST)):
            if path.startswith(LATEST):
                path = f"{DOWNLOAD}{latest()}/{path[len(LATEST):]}"
            file = ROOT / "download" / path[len(DOWNLOAD):]
            if file.is_file():
                body = file.read_bytes()
        self.reply(body)

class Health(GitHub):
    def do_GET(self):
        file = pathlib.Path("/run/health.json")
        self.reply(file.read_bytes() if self.path == "/api/health" and file.is_file() else None)

address = ("127.0.0.1", 8080)
if sys.argv[1] == "--health-only" and len(sys.argv) > 2:
    address = (sys.argv[2], int(sys.argv[3]))
if sys.argv[1] != "--health-only":
    if len(sys.argv) > 4:
        address = (sys.argv[3], int(sys.argv[4]))
    github = http.server.ThreadingHTTPServer(("127.0.0.1", 443), GitHub)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(sys.argv[1], sys.argv[2])
    github.socket = context.wrap_socket(github.socket, server_side=True)
    threading.Thread(target=github.serve_forever, daemon=True).start()
http.server.ThreadingHTTPServer(address, Health).serve_forever()
