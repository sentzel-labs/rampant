"""A client of rampant-tui's dev control socket (`rampant-tui --control`).

The protocol is a JSON object a line each way; see
crates/rampant-tui/src/control/mod.rs. Standard library only.

    python3 scripts/tui_control.py SOCKET '{"op":"state"}'

prints the reply, and exits 1 if it says `"ok": false`.
"""

import json
import socket
import sys


class ControlError(Exception):
    """A reply with `"ok": false`; `reply` holds it, screen and all."""

    def __init__(self, reply):
        super().__init__(reply.get("error", "request failed"))
        self.reply = reply


class Control:
    """One connection to the socket, sending a request at a time."""

    def __init__(self, path, timeout=60):
        self.sock = socket.socket(socket.AF_UNIX)
        self.sock.settimeout(timeout)
        self.sock.connect(str(path))
        self.stream = self.sock.makefile("rb")

    def close(self):
        self.stream.close()
        self.sock.close()

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()

    def raw(self, request):
        """Sends `request` (a dict) and returns the reply, failed or not."""
        self.sock.sendall(json.dumps(request).encode() + b"\n")
        line = self.stream.readline()
        if not line.endswith(b"\n"):
            raise ConnectionError("rampant-tui closed the control socket")
        return json.loads(line)

    def request(self, op, **fields):
        reply = self.raw(dict(op=op, **fields))
        if not reply.get("ok"):
            raise ControlError(reply)
        return reply

    def screen(self, styles=False):
        """The screen's text, a line per row."""
        return "\n".join(self.request("screen", styles=styles)["lines"])

    def keys(self, *keys):
        """Presses keys: tokens such as "C-f", "?", "Enter", "ctrl-shift-s"."""
        self.request("keys", keys=" ".join(keys))

    def type(self, text):
        self.request("type", text=text)

    def paste(self, text):
        self.request("paste", text=text)

    def resize(self, width, height):
        self.request("resize", width=width, height=height)

    def state(self):
        return self.request("state")

    def wait(self, appears=None, disappears=None, idle_ms=None, timeout=10):
        """Waits until the screen shows `appears`, no longer shows
        `disappears` and has stayed the same `idle_ms`; returns its text.
        With no condition, waits for the screen to be idle."""
        fields = dict(timeout_ms=int(timeout * 1000))
        for name, value in (("appears", appears), ("disappears", disappears),
                            ("idle_ms", idle_ms)):
            if value is not None:
                fields[name] = value
        # The socket's own timeout must outlast the wait.
        self.sock.settimeout(timeout + 30)
        return "\n".join(self.request("wait", **fields)["lines"])


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit("usage: tui_control.py SOCKET JSON")
    with Control(sys.argv[1]) as control:
        answer = control.raw(json.loads(sys.argv[2]))
    print(json.dumps(answer, indent=2, ensure_ascii=False))
    sys.exit(0 if answer.get("ok") else 1)
