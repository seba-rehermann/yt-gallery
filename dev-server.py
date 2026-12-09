#!/usr/bin/env python3
"""Sirve el src actual de YT Gallery para `cargo tauri dev`, sin caché."""

import os
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import unquote, urlparse

# Relativo a este archivo: funciona sin importar dónde esté la carpeta.
ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "src")
HOST = "127.0.0.1"
PORT = 1420


class Handler(SimpleHTTPRequestHandler):
    def __init__(self, *args, **kwargs):
        super().__init__(*args, directory=ROOT, **kwargs)

    def do_GET(self):
        path = unquote(urlparse(self.path).path)
        if ".." in path.split("/"):
            self.send_error(403)
            return
        super().do_GET()

    def end_headers(self):
        self.send_header("Cache-Control", "no-store")
        super().end_headers()

    def log_message(self, fmt, *args):
        return


class Server(ThreadingHTTPServer):
    allow_reuse_address = True


if __name__ == "__main__":
    Server((HOST, PORT), Handler).serve_forever()
