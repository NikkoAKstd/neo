#!/usr/bin/env python3
"""L'agent au travail dans un dossier de la machine : `neo --tools local`, dans un vrai pseudo-terminal, face au faux
modèle (fake-model.mjs), qui fait ce que le message lui dicte. Une écriture, une commande et un script approuvés, une
dispersion Matrix jusqu'à son rapport ; puis Ctrl-C et la fermeture du terminal, après quoi rien de ce que neo a lancé
ne doit rester.

Bibliothèque standard seulement. Usage : terminal.py NEO   (NEO_HOME et la clé factice sont déjà en place)
"""
import fcntl, os, pty, re, select, signal, struct, subprocess, sys, tempfile, termios, time

PROMPT, CARD, WAIT = "❯", "(default) >", 60


def running(mark):
    """Les processus de la machine dont la ligne de commande contient `mark`."""
    lines = subprocess.run(["ps", "-Awwo", "pid=,command="], capture_output=True, text=True, check=True).stdout.splitlines()
    return [l.strip() for l in lines if mark in l and int(l.split()[0]) != os.getpid()]


class Terminal:
    def __init__(self, neo, folder):
        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            os.chdir(folder)
            os.environ.update(TERM="xterm-256color", NO_COLOR="1", LANG="en_US.UTF-8")
            os.execv(neo, [neo, "--tools", "local"])
        fcntl.ioctl(self.fd, termios.TIOCSWINSZ, struct.pack("HHHH", 50, 200, 0, 0))
        self.seen, self.at = b"", 0

    def text(self, start=0):
        return re.sub(rb"\x1b(\[[0-9;?]*[ -/]*[@-~]|\][^\x07]*\x07|.)|\r", b"", self.seen[start:]).decode("utf-8", "replace")

    def pump(self, wait=0.1):
        if self.fd is None:
            time.sleep(wait)
        elif select.select([self.fd], [], [], wait)[0]:
            try:
                self.seen += os.read(self.fd, 65536)
            except OSError:  # le terminal est fermé
                time.sleep(wait)

    def expect(self, *wanted):
        """Attend un de ces textes dans ce qui n'a pas encore été lu ; rend ce qui le précède, lui compris."""
        end = time.time() + WAIT
        while time.time() < end:
            new = self.text(self.at)
            if any(w in new for w in wanted):
                self.at = len(self.seen)
                return new
            self.pump()
        raise SystemExit(f"« {' » ou « '.join(wanted)} » n'est pas apparu ; fin de l'écran :\n{self.text()[-1500:]}")

    def until(self, what, true, seconds=WAIT):
        """Attend qu'une condition soit vraie, en continuant de lire l'écran."""
        end = time.time() + seconds
        while not true():
            if time.time() > end:
                raise SystemExit(f"attendu en vain : {what} ; fin de l'écran :\n{self.text()[-1500:]}")
            self.pump()

    def quiet(self, seconds=0.6):
        """Laisse l'écran finir de se dessiner."""
        end = time.time() + seconds
        while time.time() < end:
            self.pump()

    def ask(self, line):
        self.quiet()
        self.at = len(self.seen)
        os.write(self.fd, line.encode())
        self.quiet(0.3)
        self.at = len(self.seen)
        os.write(self.fd, b"\r")

    def approve(self, *wanted):
        card = self.expect(CARD)
        for w in wanted:
            check(w in " ".join(card.replace("│", " ").split()), f"la carte ne dit pas « {w} » :\n{card}")
        self.quiet(0.3)
        os.write(self.fd, b"o\r")


def check(true, why):
    if not true:
        raise SystemExit(why)


def main():
    neo = os.path.abspath(sys.argv[1])
    folder = os.path.realpath(tempfile.mkdtemp(prefix="neo-trial-"))
    path = lambda name: os.path.join(folder, name)
    read = lambda name: open(path(name)).read()
    # Une durée que personne d'autre n'emploie : c'est elle qui reconnaît, dans `ps`, ce que neo a lancé.
    mark = f"sleep {700000 + os.getpid()}"

    t = Terminal(neo, folder)
    banner = t.expect(PROMPT)
    check("nothing is isolated" in banner, f"la bannière ne dit pas que rien n'est isolé :\n{banner}")

    t.ask("write: note.txt from-a-file")
    t.approve("from-a-file")
    t.expect("tool said:")
    check(read("note.txt").strip() == "from-a-file", "le fichier n'est pas écrit")

    t.ask('run: echo "key=[$OPEN_ROUTER_KEY] home=[$NEO_HOME]" > env.txt; echo from-a-command')
    t.approve("from-a-command")
    t.expect("tool said:")
    check(read("env.txt").strip() == "key=[] home=[]", f"la commande voit les réglages de neo : {read('env.txt')}")

    t.ask("script: from neo_tools import shell_exec; print(shell_exec(command='echo from-a-script > script.txt'))")
    t.approve("without isolation")
    t.approve("echo from-a-script")
    t.expect("tool said:")
    check(read("script.txt").strip() == "from-a-script", "l'outil appelé par le script n'a rien fait")

    t.ask("/matrix on")
    t.expect("mode on")
    t.ask("matrix: echo 1 > one.txt | echo 2 > two.txt")
    t.approve(".txt")
    t.approve(".txt")
    t.expect("the report came back")
    check(read("one.txt") + read("two.txt") == "1\n2\n", "les agents n'ont pas fait leur travail")
    print("un fichier, une commande, un script et une dispersion Matrix : faits", flush=True)

    # Un programme détaché de sa commande (nohup, arrière-plan) compte aussi.
    t.ask(f"matrix: {mark} | nohup {mark} > /dev/null 2>&1 & {mark}")
    t.approve(mark)
    t.approve(mark)
    t.until("trois processus des agents", lambda: len([p for p in running(mark) if "sh -c" not in p]) >= 3)
    os.write(t.fd, b"\x03")
    t.until("la fin des processus des agents après Ctrl-C", lambda: not running(mark), 20)
    t.expect(PROMPT)

    script = f"script: import subprocess; subprocess.Popen('{mark}'.split(), start_new_session=True)\\nwhile True: pass"
    t.ask(script)
    t.approve("without isolation")
    t.until("le processus du script", lambda: running(mark))
    os.write(t.fd, b"\x03")
    t.until("la fin du script et de son processus après Ctrl-C", lambda: not running(mark), 20)
    t.expect(PROMPT)

    t.ask(f"run: {mark}")
    t.approve(mark)
    t.until("la commande", lambda: running(mark))
    os.close(t.fd)  # la fenêtre du terminal se ferme
    t.fd = None
    t.until("la fin de la commande après la fermeture du terminal", lambda: not running(mark), 20)
    t.until("la fin de neo", lambda: os.waitpid(t.pid, os.WNOHANG)[0] == t.pid, 20)
    print("un fichier, une commande, un script et une dispersion Matrix ; après Ctrl-C et la fermeture du terminal, rien ne reste")


if __name__ == "__main__":
    main()
