#!/usr/bin/env python3
"""zw-unmaximize.py — 用 EWMH ClientMessage 解除 X11 窗口的最大化状态。

为什么不用 xdotool：openbox 处于最大化状态的窗口会忽略/覆盖 resize 请求，
而 ToggleMaximize 在 rc.xml 里只绑在标题栏双击（Electron 无边框窗口没有标题栏），
键模拟走不通。标准做法是向 root 窗口发 _NET_WM_STATE ClientMessage
（action=REMOVE, props=MAXIMIZED_VERT/HORZ）。纯 ctypes 调 libX11，不依赖 python-xlib。

用法：python3 zw-unmaximize.py [DISPLAY] <window_id>
例：DISPLAY=:1 python3 zw-unmaximize.py :1 8388611
"""
import ctypes
import ctypes.util
import sys

# EWMH _NET_WM_STATE message actions
_NET_WM_STATE_REMOVE = 0


class XClientMessageEvent(ctypes.Structure):
    _fields_ = [
        ("type", ctypes.c_int),
        ("serial", ctypes.c_ulong),
        ("send_event", ctypes.c_int),
        ("display", ctypes.c_void_p),
        ("window", ctypes.c_ulong),
        ("message_type", ctypes.c_ulong),
        ("format", ctypes.c_int),
        ("data", ctypes.c_long * 5),
    ]


class XEvent(ctypes.Union):
    _fields_ = [("xclient", XClientMessageEvent), ("pad", ctypes.c_long * 24)]


def unmaximize(disp_str, wid):
    path = ctypes.util.find_library("X11") or "libX11.so.6"
    xlib = ctypes.cdll.LoadLibrary(path)
    xlib.XOpenDisplay.restype = ctypes.c_void_p
    xlib.XInternAtom.restype = ctypes.c_ulong
    disp = xlib.XOpenDisplay(disp_str.encode())
    if not disp:
        raise SystemExit("zw-unmaximize: cannot open display %s" % disp_str)
    root = xlib.XDefaultRootWindow(disp)

    def atom(name):
        return xlib.XInternAtom(disp, name.encode(), False)

    ev = XEvent()
    ev.xclient.type = 33  # ClientMessage
    ev.xclient.window = wid
    ev.xclient.message_type = atom("_NET_WM_STATE")
    ev.xclient.format = 32
    ev.xclient.data[0] = _NET_WM_STATE_REMOVE
    ev.xclient.data[1] = atom("_NET_WM_STATE_MAXIMIZED_VERT")
    ev.xclient.data[2] = atom("_NET_WM_STATE_MAXIMIZED_HORZ")
    ev.xclient.data[3] = 1  # source indication: normal application
    ev.xclient.data[4] = 0
    # SubstructureRedirect | SubstructureNotify —— 发给 root 让 WM 处理
    mask = (1 << 20) | (1 << 19)
    xlib.XSendEvent(disp, root, 0, mask, ctypes.byref(ev))
    xlib.XFlush(disp)
    xlib.XCloseDisplay(disp)


if __name__ == "__main__":
    argv = sys.argv[1:]
    if len(argv) == 2:
        disp, win = argv
    elif len(argv) == 1:
        import os
        disp = os.environ.get("DISPLAY", ":1")
        win = argv[0]
    else:
        raise SystemExit(__doc__)
    unmaximize(disp, int(win))
