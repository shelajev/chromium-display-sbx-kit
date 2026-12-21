"""Protocol test with private sockets, synthetic text, and no desktop connection."""
import os
import select
import socket
import struct
import subprocess
import sys
import tempfile
import time


def words(*values):
    return struct.pack(f"={len(values)}I", *values)


def word(data, offset=0):
    return struct.unpack_from("=I", data, offset)[0]


def string(value):
    data = value.encode() + b"\0"
    return words(len(data)) + data + bytes(-len(data) % 4)


class Wire:
    def __init__(self, sock):
        self.socket = sock
        sock.settimeout(3)
        self.fds = []

    def send(self, obj, opcode, data=b"", fd=None):
        msg = words(obj, ((8 + len(data)) << 16) | opcode) + data
        ancillary = [] if fd is None else [(socket.SOL_SOCKET, socket.SCM_RIGHTS, words(fd))]
        self.socket.sendmsg([msg], ancillary)

    def recv(self):
        header, ancillary, _, _ = self.socket.recvmsg(8, 1024, socket.MSG_WAITALL)
        for _, _, data in ancillary:
            self.fds.extend(struct.unpack(f"={len(data)//4}I", data))
        obj, code = struct.unpack("=II", header)
        size = (code >> 16) - 8
        data = self.socket.recv(size, socket.MSG_WAITALL) if size else b""
        return obj, code & 65535, data

    def until(self, obj, opcode):
        while True:
            target, event, data = self.recv()
            if (target, event) == (obj, opcode):
                return data
            if (target, event) == (1, 0):
                raise AssertionError(data)


def guest_connection(path):
    sock = socket.socket(socket.AF_UNIX)
    sock.connect(path)
    guest = Wire(sock)
    guest.send(1, 1, words(2))
    guest.send(1, 0, words(3))
    ids = {}
    while True:
        obj, op, data = guest.recv()
        if obj == 3:
            break
        if obj == 2:
            ids[data[8:7+word(data, 4)].decode()] = word(data)
    for name, version, obj in [("wl_compositor", 4, 4), ("wl_seat", 5, 5),
                                ("wl_data_device_manager", 3, 6), ("xdg_wm_base", 3, 7)]:
        guest.send(2, 0, words(ids[name]) + string(name) + words(version, obj))
    guest.send(6, 1, words(8, 5))
    guest.send(4, 0, words(9))
    guest.send(7, 2, words(10, 9))
    guest.send(10, 1, words(11))
    guest.send(9, 6)
    guest.send(10, 4, guest.until(10, 0))
    guest.globals = ids
    return guest


def accept_bridge(server):
    host = Wire(server.accept()[0])
    registry = word(host.until(1, 1))
    for n, (name, version) in enumerate([("wl_compositor", 4), ("wl_seat", 5),
                                         ("wl_data_device_manager", 3), ("wl_shm", 1),
                                         ("xdg_wm_base", 3)], 1):
        host.send(registry, 0, words(n) + string(name) + words(version))
    host.send(word(host.until(1, 0)), 0, words(0))
    ids = {}
    while True:
        obj, op, data = host.recv()
        if obj == registry:
            name = data[8:7+word(data, 4)].decode()
            ids[name] = word(data, -4)
            if name == "wl_seat":
                host.send(ids[name], 0, words(2))
        elif obj == ids.get("wl_compositor"):
            surface = word(data)
        elif obj == ids.get("xdg_wm_base") and op == 2:
            ids["xdg_surface"] = word(data)
        elif obj == ids.get("wl_data_device_manager") and op == 1:
            device = word(data)
        elif obj == ids.get("wl_seat") and op == 1:
            keyboard = word(data)
            break
    host.send(keyboard, 1, words(10, surface, 0))
    return host, device, keyboard, surface, ids


def transfer(requester, obj, op, provider, source, event, payload):
    read, write = os.pipe()
    requester.send(obj, op, string("text/plain;charset=utf-8"), write)
    os.close(write)
    data = provider.until(source, event)
    assert data[4:4+word(data)] == b"text/plain;charset=utf-8\0"
    fd = provider.fds.pop(0)
    os.write(fd, payload)
    os.close(fd)
    assert select.select([read], [], [], 3)[0]
    assert os.read(read, 4096) == payload
    os.close(read)


def check_window_focus(guest, host, keyboard):
    # A second Chromium toplevel shares the same outer host window. No
    # extra host keyboard enter event accompanies its opening or closing.
    guest.send(5, 1, words(13))
    guest.until(13, 0)
    os.close(guest.fds.pop(0))  # keymap
    assert word(guest.until(13, 1), 4) == 9
    guest.send(4, 0, words(14))
    guest.send(7, 2, words(15, 14))
    guest.send(15, 1, words(16))
    guest.send(14, 6)
    guest.send(15, 4, guest.until(15, 0))
    assert word(guest.until(13, 1), 4) == 14
    # Synthetic protocol events only, with no browser or host session.
    for state in (1, 0):
        host.send(keyboard, 3, words(18 + state, 90, 30, state))
        assert guest.until(13, 3)[8:] == words(30, state)
    guest.send(16, 0)
    guest.send(15, 0)
    guest.send(14, 0)
    assert word(guest.until(13, 1), 4) == 9
    for serial, state in ((20, 1), (21, 0)):
        host.send(keyboard, 3, words(serial, 100, 31, state))
        assert guest.until(13, 3)[8:] == words(31, state)
    print("Keyboard focus followed the second window and returned to the first")


def check_bubble(guest, host, ids, surface):
    # Fake an ordinary page plus an input-bearing Chromium child surface.
    for name, obj in [("wl_shm", 17), ("wl_subcompositor", 18)]:
        guest.send(2, 0, words(guest.globals[name]) + string(name) + words(1, obj))
    guest.send(5, 0, words(19))
    with tempfile.TemporaryFile() as backing:
        backing.truncate(65536)
        backing.seek(48000)
        backing.write(words(0xff1144cc) * 400)
        guest.send(17, 0, words(20, 65536), backing.fileno())
    guest.send(20, 0, words(21, 0, 100, 100, 400, 0))
    guest.send(9, 1, words(21, 0, 0))
    guest.send(9, 6)

    def sync(callback):
        guest.send(1, 0, words(callback))
        guest.until(callback, 0)

    sync(14)
    host.send(ids["wl_seat"], 0, words(3))
    pointer = word(host.until(ids["wl_seat"], 0))
    host.send(pointer, 0, words(30, surface, 45*256, 37*256))
    # A compositor may have given the root focus when we bound wl_pointer.
    # Wait for the first frame so either behavior starts at the same point.
    guest.until(19, 5)

    guest.send(4, 0, words(22))
    guest.send(18, 1, words(23, 22, 9))
    guest.send(23, 1, words(40, 30))
    guest.send(20, 0, words(24, 40000, 40, 40, 160, 0))
    guest.send(22, 1, words(24, 0, 0))
    guest.send(22, 6)
    guest.send(9, 6)
    sync(14)

    def click(serial, target, x, y):
        host.send(pointer, 3, words(serial, 100, 272, 1))
        host.send(pointer, 3, words(serial+1, 101, 272, 0))
        while True:
            obj, event, data = guest.recv()
            if obj == 19 and event == 3:
                raise AssertionError(f"button delivered before entering surface {target}")
            if obj == 19 and event == 0:
                assert data[4:] == words(target, x*256, y*256)
                break
        for state in (1, 0):
            data = guest.until(19, 3)
            assert data[8:] == words(272, state)
            if state:
                press = word(data)
        return press

    click(31, 22, 5, 7)
    # An empty input region on the same visible surface lets clicks through.
    guest.send(4, 1, words(25))
    guest.send(22, 5, words(25))
    guest.send(22, 6)
    guest.send(9, 6)
    sync(14)
    press = click(33, 9, 45, 37)
    print("Child surface click, local coordinates and input region passed")

    # A separate xdg_popup with a two-pixel shadow. Its window geometry
    # starts at (40,30), so the surface itself starts at (38,28).
    guest.send(7, 1, words(26))
    guest.send(26, 1, words(16, 16))
    guest.send(26, 2, words(39, 29, 2, 2))
    guest.send(26, 4, words(8))  # bottom right
    guest.send(4, 0, words(27))
    guest.send(7, 2, words(28, 27))
    guest.send(28, 2, words(29, 10, 26))
    guest.send(29, 1, words(5, press))
    guest.send(27, 6)
    assert guest.until(29, 0) == words(40, 30, 16, 16)
    guest.send(28, 4, guest.until(28, 0))
    guest.send(28, 3, words(2, 2, 16, 16))
    guest.send(20, 0, words(30, 48000, 20, 20, 80, 0))
    guest.send(27, 1, words(30, 0, 0))
    guest.send(27, 6)
    sync(14)
    submenu_press = click(35, 27, 7, 9)

    # Ask for the first composited buffer only after the popup has mapped.
    host.send(ids["xdg_surface"], 0, words(42))
    host.until(ids["wl_shm"], 0)
    fd = host.fds.pop()
    assert os.pread(fd, 4, (37 * 1120 + 45) * 4) == words(0xff1144cc)
    os.close(fd)

    # A nested menu uses the parent's geometry, independent of its shadow.
    guest.send(26, 2, words(1, 2, 2, 2))
    guest.send(4, 0, words(31))
    guest.send(7, 2, words(32, 31))
    guest.send(32, 2, words(33, 28, 26))
    guest.send(33, 1, words(5, submenu_press))
    guest.send(31, 6)
    assert guest.until(33, 0) == words(2, 3, 16, 16)
    guest.send(32, 4, guest.until(32, 0))
    guest.send(20, 0, words(34, 52000, 16, 16, 64, 0))
    guest.send(31, 1, words(34, 0, 0))
    guest.send(31, 6)
    sync(14)
    click(36, 31, 3, 4)
    # Neither positioner requests adjustments. The mirror has no desktop
    # outside the right edge, so the top menu must slide and its child flip.
    guest.send(26, 2, words(1109, 29, 2, 2))
    guest.send(29, 2, words(26, 45))
    assert guest.until(29, 2) == words(45)
    assert guest.until(29, 0) == words(1104, 30, 16, 16)
    guest.send(28, 4, guest.until(28, 0))
    guest.send(27, 6)
    sync(14)
    guest.send(26, 2, words(15, 2, 2, 2))
    guest.send(33, 2, words(26, 46))
    assert guest.until(33, 2) == words(46)
    assert guest.until(33, 0) == words(0xfffffff0, 3, 16, 16)
    guest.send(32, 4, guest.until(32, 0))
    guest.send(31, 6)
    sync(14)
    host.send(pointer, 2, words(110, 1111*256, 37*256))
    click(38, 27, 9, 9)
    host.send(pointer, 2, words(111, 1091*256, 37*256))
    click(40, 31, 3, 4)
    print("Right-edge menu and left-opening submenu input passed")
    guest.send(33, 0)
    guest.send(32, 0)
    guest.send(31, 0)
    guest.send(26, 2, words(59, 49, 2, 2))
    guest.send(29, 2, words(26, 47))
    assert guest.until(29, 2) == words(47)
    assert guest.until(29, 0) == words(60, 50, 16, 16)
    guest.send(28, 4, guest.until(28, 0))
    guest.send(27, 6)
    sync(14)
    host.send(pointer, 2, words(112, 45*256, 37*256))
    click(37, 9, 45, 37)
    host.send(ids["keyboard"], 2, words(48, surface))
    guest.until(29, 1)  # popup_done
    guest.send(29, 0)
    guest.send(28, 0)
    guest.send(27, 0)
    print("Popup compositing, shadow offset, input and reposition passed")

    # A non-grabbing bubble can appear under a stationary pointer.
    host.send(ids["keyboard"], 1, words(49, surface, 0))
    guest.send(26, 2, words(39, 29, 2, 2))
    guest.send(4, 0, words(35))
    guest.send(7, 2, words(36, 35))
    guest.send(36, 2, words(37, 10, 26))
    guest.send(35, 6)
    assert guest.until(37, 0) == words(40, 30, 16, 16)
    guest.send(36, 4, guest.until(36, 0))
    guest.send(35, 1, words(34, 0, 0))
    guest.send(35, 6)
    sync(14)
    click(50, 35, 5, 7)
    guest.send(37, 0)
    guest.send(36, 0)
    guest.send(35, 0)
    print("Non-grabbing bubble input passed")


def check(server, path, control):
    guest = guest_connection(path)
    show = subprocess.Popen([sys.argv[1], "show"])
    host, device, keyboard, surface, ids = accept_bridge(server)
    manager = ids["wl_data_device_manager"]
    assert show.wait(timeout=3) == 0
    offer = 0xff000000
    host.send(device, 0, words(offer))
    host.send(offer, 0, string("image/png"))
    host.send(offer, 0, string("text/plain;charset=utf-8"))
    host.send(device, 5, words(offer))
    incoming = word(guest.until(8, 5))
    if not incoming:
        incoming = word(guest.until(8, 5))
    transfer(guest, incoming, 1, host, offer, 1, "paste ✓".encode())
    print("Paste passed")
    guest.send(6, 0, words(12))
    check_window_focus(guest, host, keyboard)
    host.send(keyboard, 3, words(21, 100, 46, 1))
    host.send(keyboard, 3, words(22, 110, 46, 0))
    host.send(ids["xdg_wm_base"], 0, words(30))
    assert host.until(ids["xdg_wm_base"], 3) == words(30)
    guest.send(12, 0, string("text/html"))
    guest.send(12, 0, string("text/plain;charset=utf-8"))
    guest.send(8, 1, words(12, 20))
    source = word(host.until(manager, 0))
    assert host.until(source, 0)[4:29] == b"text/plain;charset=utf-8\0"
    assert host.until(device, 1) == words(source, 22)
    # Re-announcing our own selection must not cancel the original source.
    host.send(device, 0, words(offer+1))
    host.send(offer+1, 0, string("text/plain;charset=utf-8"))
    host.send(device, 5, words(offer+1))
    transfer(host, source, 1, guest, 12, 1, b"copy test")
    print("Copy passed")
    host.send(source, 2)
    host.send(device, 0, words(offer+2))
    host.send(offer+2, 0, string("text/plain;charset=utf-8"))
    host.send(device, 5, words(offer+2))
    guest.until(12, 2)
    active = word(guest.until(8, 5))
    assert active
    host.send(keyboard, 2, words(23, surface))
    assert guest.until(8, 5) == words(0)
    read, write = os.pipe()
    guest.send(active, 1, string("text/plain;charset=utf-8"), write)
    os.close(write)
    assert select.select([read], [], [], 3)[0]
    assert os.read(read, 1) == b""
    os.close(read)
    print("Stale offer denied after focus loss")
    host.send(keyboard, 1, words(24, surface, 0))
    ids["keyboard"] = keyboard
    check_bubble(guest, host, ids, surface)
    control("hide")
    assert "hidden windows=1" in control("status")
    show = subprocess.Popen([sys.argv[1], "show"])
    host, *_ = accept_bridge(server)
    assert show.wait(timeout=3) == 0
    assert "attached" in control("status")
    print("Detach and reattach passed")
    guest.send(11, 0)
    guest.send(10, 0)
    guest.send(9, 0)
    guest.send(1, 0, words(14))
    guest.until(14, 0)
    for _ in range(20):
        if "hidden" in control("status"):
            break
        time.sleep(.02)
    assert "hidden" in control("status")
    print("Closing the last guest window detached the host")


with tempfile.TemporaryDirectory() as runtime:
    os.environ["XDG_RUNTIME_DIR"] = runtime
    os.environ["BRIDGE_DISPLAY"] = runtime + "/mock"
    server = socket.socket(socket.AF_UNIX)
    server.bind(os.environ["BRIDGE_DISPLAY"])
    server.listen()
    server.settimeout(4)
    proc = subprocess.Popen([sys.argv[1], "serve"])
    try:
        for _ in range(100):
            if os.path.exists(runtime + "/chrome-control"):
                break
            time.sleep(.02)
        check(server, runtime + "/chrome-private",
              lambda cmd: subprocess.check_output([sys.argv[1], cmd], text=True))
    finally:
        proc.terminate()
        proc.wait()
