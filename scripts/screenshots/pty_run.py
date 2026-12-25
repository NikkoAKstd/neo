#!/usr/bin/env python3
"""Lance une commande dans un pseudo-terminal, lui envoie des saisies scriptées et écrit tout ce qu'elle affiche.

Bibliothèque standard seulement. Usage :
    pty_run.py --out sortie.raw --cols 100 --rows 32 --steps steps.json -- neo --continue

`steps.json` : liste de {"expect": "texte attendu", "send": "saisie\\r", "pause": 0.3}. On attend `expect` dans la
sortie (au plus `--timeout` secondes, sinon on échoue), on patiente `pause` seconde, puis on envoie `send`.
Un pas sans `expect` envoie tout de suite. À la fin, la commande reçoit `--eof` (par défaut Ctrl-D) puis on la
laisse finir ; on la tue au bout de `--grace` secondes.
"""
import argparse, fcntl, json, os, pty, re, select, signal, struct, sys, termios, time


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", required=True)
    ap.add_argument("--cols", type=int, default=100)
    ap.add_argument("--rows", type=int, default=30)
    ap.add_argument("--steps", default="[]")
    ap.add_argument("--timeout", type=float, default=30)
    ap.add_argument("--grace", type=float, default=6)
    ap.add_argument("--eof", default="\x04")
    ap.add_argument("cmd", nargs=argparse.REMAINDER)
    a = ap.parse_args()
    cmd = a.cmd[1:] if a.cmd and a.cmd[0] == "--" else a.cmd
    steps = json.load(open(a.steps)) if os.path.exists(a.steps) else json.loads(a.steps)

    pid, fd = pty.fork()
    if pid == 0:
        os.environ.setdefault("TERM", "xterm-256color")
        os.environ.setdefault("COLORTERM", "truecolor")
        os.execvp(cmd[0], cmd)
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", a.rows, a.cols, 0, 0))

    buf = bytearray()

    state = {"alive": True}

    def pump(wait):
        """Lit ce qui arrive ; rend vrai si des octets ont été reçus. `state["alive"]` tombe à faux à la fermeture."""
        r, _, _ = select.select([fd], [], [], wait)
        if not r:
            return False
        try:
            data = os.read(fd, 65536)
        except OSError:
            data = b""
        if not data:
            state["alive"] = False
            return False
        buf.extend(data)
        return True

    for st in steps:
        want = st.get("expect")
        if want:
            needle = want.encode()
            deadline = time.time() + a.timeout
            start = len(buf) if st.get("fresh") else 0
            while needle not in bytes(buf[start:]) and state["alive"] and time.time() < deadline:
                pump(0.1)
            if needle not in bytes(buf[start:]):
                seen = re.sub(rb"\x1b(\[[0-9;?]*[ -/]*[@-~]|\][^\x07]*\x07|.)", b"", bytes(buf)).decode("utf-8", "replace")
                sys.exit(f"pty_run: « {want} » n'est pas apparu ; fin de l'écran :\n{seen[-1500:]}")
            # `expect` s'applique à ce qui suit le pas précédent : on se repositionne après la correspondance.
        time.sleep(st.get("pause", 0.2))
        while state["alive"] and pump(0.05):
            pass
        if st.get("send") is not None:
            os.write(fd, st["send"].encode())
        # Laisse le temps de répondre avant le pas suivant (sauf ordre contraire).
        time.sleep(st.get("settle", 0.1))

    if a.eof:
        try:
            os.write(fd, a.eof.encode())
        except OSError:
            pass
    deadline = time.time() + a.grace
    while state["alive"] and time.time() < deadline:
        pump(0.1)
    try:
        os.kill(pid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    os.waitpid(pid, 0)
    # Une animation tuée au milieu d'une image : on garde les images entières (mode 2026, début et fin).
    begin, end = buf.rfind(b"\x1b[?2026h"), buf.rfind(b"\x1b[?2026l")
    if begin > end:
        del buf[begin:]
    open(a.out, "wb").write(buf)


if __name__ == "__main__":
    main()
