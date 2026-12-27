#!/usr/bin/env python3
"""Test de deploy/docker-sandbox/rootfs/bin/neo-front (la porte sans mot de passe du sandbox), sans réseau ni root :
un faux serveur note ce qu'il reçoit, et on parle au relais en octets bruts."""
import os
import socket
import subprocess
import sys
import threading
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
FRONT = os.path.join(ROOT, "deploy/docker-sandbox/rootfs/bin/neo-front")
LOGIN = "moi@sandbox.local"
received = []


def upstream(listener):
    while True:
        conn, _ = listener.accept()
        threading.Thread(target=serve, args=(conn,), daemon=True).start()


def serve(conn):
    with conn:
        data = b""
        while b"\r\n\r\n" not in data:
            data += conn.recv(4096)
        head, _, body = data.partition(b"\r\n\r\n")
        fields = dict(line.lower().split(b": ", 1) for line in head.split(b"\r\n")[1:])
        if fields.get(b"upgrade") == b"websocket":
            conn.sendall(b"HTTP/1.1 101 Switching Protocols\r\n\r\n")
            while chunk := conn.recv(4096):
                conn.sendall(b"echo:" + chunk)
            return
        while len(body) < int(fields.get(b"content-length", 0)):
            body += conn.recv(4096)
        conn.settimeout(0.3)  # ce qui viendrait après le corps annoncé
        try:
            body += conn.recv(4096)
        except TimeoutError:
            pass
        received.append((head.decode(), body))
        conn.sendall(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nok")


class FrontTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        listener = socket.create_server(("127.0.0.1", 0))
        threading.Thread(target=upstream, args=(listener,), daemon=True).start()
        cls.front = subprocess.Popen(
            [sys.executable, FRONT, LOGIN, "0", str(listener.getsockname()[1])], stdout=subprocess.PIPE, text=True
        )
        cls.port = int(cls.front.stdout.readline().rsplit(" ", 1)[1])

    @classmethod
    def tearDownClass(cls):
        cls.front.kill()
        cls.front.wait()
        cls.front.stdout.close()

    def setUp(self):
        received.clear()

    def send(self, lines, body=b""):
        with socket.create_connection(("127.0.0.1", self.port), timeout=5) as c:
            c.sendall("\r\n".join(lines).encode() + b"\r\n\r\n" + body)
            answer = b""
            while chunk := c.recv(4096):
                answer += chunk
        return answer

    def test_identity_is_set_and_never_taken_from_the_browser(self):
        answer = self.send(
            ["GET /a HTTP/1.1", "Host: localhost:4180", "X-Forwarded-User: intrus", "x_forwarded_user: intrus",
             "Tailscale-User-Login: intrus", "Connection: keep-alive"]
        )
        self.assertIn(b"200 OK", answer)
        head = received[0][0]
        self.assertNotIn("intrus", head)
        self.assertEqual(head.count(f"X-Forwarded-User: {LOGIN}"), 1)
        self.assertIn("Connection: close", head)
        self.assertNotIn("keep-alive", head)

    def test_local_names_and_own_origin_pass(self):
        for host in ("localhost:4180", "127.0.0.1:4180", "[::1]:4180", "localhost:8080"):
            answer = self.send(["GET / HTTP/1.1", f"Host: {host}", f"Origin: http://{host}"])
            self.assertIn(b"200 OK", answer, host)

    def test_other_hosts_and_origins_are_refused(self):
        for extra in (
            ["Host: evil.example:4180"],
            ["Host: localhost.evil.example"],
            ["Host: 192.168.1.10:4180"],
            ["Host: localhost:4180", "Host: localhost:4180"],
            ["Host: localhost:4180", "Origin: https://evil.example"],
            ["Host: localhost:4180", "Origin: http://localhost:3000"],
            ["Host: localhost:4180", "Origin: null"],
        ):
            answer = self.send(["GET / HTTP/1.1", *extra])
            self.assertIn(b"403 Forbidden", answer, extra)
        self.assertEqual(received, [])

    def test_ambiguous_requests_are_refused(self):
        host = "Host: localhost"
        for lines in (
            ["GET http://evil.example/ HTTP/1.1", host],
            ["POST / HTTP/1.1", host, "Transfer-Encoding: chunked"],
            ["POST / HTTP/1.1", host, "Content-Length: 1", "Content-Length: 2"],
            ["GET / HTTP/1.1", host, " X-Forwarded-User: intrus"],
            ["GET / HTTP/1.1", host, "X-A: 1\nX-Forwarded-User: intrus"],
        ):
            self.assertIn(b"HTTP/1.1 4", self.send(lines), lines)
        self.assertEqual(received, [])

    def test_only_the_announced_body_reaches_the_server(self):
        second = b"GET /b HTTP/1.1\r\nHost: localhost\r\nX-Forwarded-User: intrus\r\n\r\n"
        self.send(["POST /a HTTP/1.1", "Host: localhost", "Content-Length: 5"], b"hello" + second)
        self.assertEqual(received[0][1], b"hello")
        self.assertEqual(len(received), 1)

    def test_websocket_stays_open_both_ways(self):
        with socket.create_connection(("127.0.0.1", self.port), timeout=5) as c:
            c.sendall(b"GET /ws HTTP/1.1\r\nHost: localhost\r\nOrigin: http://localhost\r\n"
                      b"Connection: keep-alive, Upgrade\r\nUpgrade: websocket\r\n\r\n")
            self.assertIn(b"101", c.recv(4096))
            for word in (b"un", b"deux"):
                c.sendall(word)
                self.assertEqual(c.recv(4096), b"echo:" + word)


if __name__ == "__main__":
    unittest.main()
