"""A Hugging Face Hub on the loopback, for the tests of the model downloads.

    model_hub.py <cache> <log> [--cut <file>] [--cert <pem> --key <pem>]

Serves the models of a fastembed cache, over HTTPS when it is given a
certificate, and prints its port. Each request adds a line to the log: the
status of the answer, the range asked for and the path. The first answer with a
part of the file to cut, or the whole, ends halfway, as a connection that is lost.
"""

import argparse
import http.server
import pathlib
import re
import ssl

parser = argparse.ArgumentParser()
parser.add_argument("cache", type=pathlib.Path)
parser.add_argument("log", type=pathlib.Path)
parser.add_argument("--cut")
parser.add_argument("--cert")
parser.add_argument("--key")
args = parser.parse_args()


class Hub(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    to_cut = args.cut

    def do_GET(self):
        found = re.fullmatch(r"/([^/]+)/([^/]+)/resolve/main/(.+)", self.path)
        asked = re.fullmatch(r"bytes=(\d+)-(\d*)", self.headers.get("Range", ""))
        repo = args.cache / "models--{}--{}".format(*found.groups()) if found else args.cache
        commit = (repo / "refs/main").read_text().strip() if found else ""
        file = repo / "snapshots" / commit / found[3] if found else repo / "none"
        if not asked or not file.is_file():
            self.answer(404, b"")
            return
        content = file.read_bytes()
        first, last = int(asked[1]), min(int(asked[2] or len(content)), len(content) - 1)
        self.answer(
            206,
            content[first : last + 1],
            # hf-hub names the blob of its cache after the tag.
            {
                "ETag": f'"{file.resolve().name}"',
                "X-Repo-Commit": commit,
                "Content-Range": f"bytes {first}-{last}/{len(content)}",
            },
            is_cut=found[3] == Hub.to_cut and last > first,
        )

    def answer(self, status, body, headers={}, is_cut=False):
        with open(args.log, "a") as log:
            log.write(f"{status} {self.headers.get('Range')} {self.path}\n")
        self.send_response(status)
        for name, value in headers.items():
            self.send_header(name, value)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        if is_cut:
            Hub.to_cut = None
            self.close_connection = True
            body = body[: len(body) // 2]
        self.wfile.write(body)

    def log_message(self, *_):
        pass


server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Hub)
# A client may hang up: one that distrusts the certificate does.
server.handle_error = lambda *_: None
if args.cert:
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(args.cert, args.key)
    server.socket = context.wrap_socket(server.socket, server_side=True)
print(server.server_address[1], flush=True)
server.serve_forever()
