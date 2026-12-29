import json, os, subprocess, sys, time
P = os.environ.get("REPO", os.getcwd())
# Sets LD_LIBRARY_PATH, VK_DRIVER_FILES and DISPLAY where the system lacks them.
ENV = os.environ.get("DESK_ENV", "/dev/null")

class Desk:
    def __init__(self, *args, size="1400x900", home=None, log="desk.log"):
        env = dict(os.environ, GPUI_KIT_DRIVER="stdin", GPUI_KIT_DRIVER_SIZE=size)
        if home:
            env["XDG_CONFIG_HOME"] = home
        cmd = f'. {ENV}; exec {os.environ.get("BIN", P + "/target/debug/pairbench-desktop")} "$@"'
        self.size = size
        self.log = open(log, "w")
        self.p = subprocess.Popen(["bash", "-c", cmd, "x", *args], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=self.log, env=env, text=True)

    def do(self, line, must=True):
        self.p.stdin.write(line + "\n")
        self.p.stdin.flush()
        while True:
            said = self.p.stdout.readline()
            if not said:
                raise SystemExit(f"the app is gone after {line!r}: {self.p.poll()}")
            if said.startswith("{"):
                break
        said = json.loads(said)
        if must and not said.get("ok"):
            raise AssertionError(f"{line}: {said}")
        return said

    def find(self, what=""):
        return self.do(f"find {what}".strip(), must=False)

    def click(self, what):
        return self.do(f"click {what}")

    def shot(self, name):
        path = f"{os.getcwd()}/{name}.png"
        self.do("frame", must=False)
        time.sleep(0.4)
        from Xlib import X, display
        from PIL import Image
        x = display.Display()
        for w in x.screen().root.query_tree().children:
            g = w.get_geometry()
            if g.width > 100 and w.get_attributes().map_state == 2:
                got = w.get_image(0, 0, g.width, g.height, X.ZPixmap, 0xFFFFFFFF)
                Image.frombytes("RGB", (g.width, g.height), got.data, "raw", "BGRX").save(path)
        x.close()
        return path

    def until(self, what, seconds=30):
        end = time.time() + seconds
        while time.time() < end:
            said = self.find(what)
            if said.get("ok") and said.get("elements"):
                return said["elements"]
            time.sleep(0.2)
        raise AssertionError(f"never there: {what}")

    def quit(self):
        self.do("quit", must=False)
        self.p.wait(10)
