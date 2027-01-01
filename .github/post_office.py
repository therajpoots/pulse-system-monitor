"""A mailbox like the one at ntfy, for tests on one PC: a letter goes to everybody who reads the same box."""
import http.server
import json
import queue
import sys
import threading

readers = {}
lock = threading.Lock()


class Office(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def box(self):
        return self.path.lstrip("/").split("?")[0].split("/")[0]

    def chunk(self, event):
        line = (json.dumps(event) + "\n").encode()
        self.wfile.write(f"{len(line):x}\r\n".encode() + line + b"\r\n")
        self.wfile.flush()

    def do_GET(self):
        letters = queue.Queue()
        with lock:
            readers.setdefault(self.box(), []).append(letters)
        self.send_response(200)
        self.send_header("Transfer-Encoding", "chunked")
        self.end_headers()
        try:
            self.chunk({"event": "open"})
            while True:
                try:
                    self.chunk({"event": "message", "message": letters.get(timeout=20)})
                except queue.Empty:
                    self.chunk({"event": "keepalive"})
        except OSError:
            pass
        finally:
            with lock:
                readers[self.box()].remove(letters)

    def do_POST(self):
        letter = self.rfile.read(int(self.headers["Content-Length"])).decode()
        with lock:
            there = list(readers.get(self.box(), []))
        for letters in there:
            letters.put(letter)
        print(f"a letter of {len(letter)} signs for {len(there)} readers", flush=True)
        self.send_response(200)
        self.send_header("Content-Length", "2")
        self.end_headers()
        self.wfile.write(b"{}")

    def log_message(self, *_):
        pass


http.server.ThreadingHTTPServer(("0.0.0.0", int(sys.argv[1])), Office).serve_forever()
