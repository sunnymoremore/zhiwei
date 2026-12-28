#!/usr/bin/env python3
"""GitHub 登录页一键填入 / 一键登录（仅容器回环 CDP，stdin 传入凭据）。

契约：stdin 为 JSON {"username": "...", "password": "...", "submit": false|true, "port": 9222}；
stdout 为 JSON {"ok": bool, "detail": "..."}。
安全红线：凭据从 stdin 读取，绝不进命令行参数、环境变量、日志或错误文本。
"""

import base64
import json
import os
import socket
import struct
import sys
import urllib.parse
import urllib.request


def emit(obj, code=0):
    sys.stdout.write(json.dumps(obj, ensure_ascii=False) + "\n")
    sys.exit(code)


def http_json(port, path):
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    with opener.open(f"http://127.0.0.1:{port}{path}", timeout=5) as r:
        return json.loads(r.read().decode("utf-8"))


class CdpClient:
    """最小 WebSocket 客户端（仅标准库），连 Chromium 回环 CDP。"""

    def __init__(self, ws_url, origin):
        u = urllib.parse.urlparse(ws_url)
        self.sock = socket.create_connection((u.hostname, u.port or 80), timeout=8)
        key = base64.b64encode(os.urandom(16)).decode()
        path = u.path + (("?" + u.query) if u.query else "")
        req = (
            f"GET {path} HTTP/1.1\r\n"
            f"Host: {u.hostname}:{u.port}\r\n"
            "Upgrade: websocket\r\n"
            "Connection: Upgrade\r\n"
            f"Sec-WebSocket-Key: {key}\r\n"
            "Sec-WebSocket-Version: 13\r\n"
            f"Origin: {origin}\r\n\r\n"
        )
        self.sock.sendall(req.encode())
        buf = b""
        while b"\r\n\r\n" not in buf:
            chunk = self.sock.recv(4096)
            if not chunk:
                raise RuntimeError("WebSocket 握手中断")
            buf += chunk
        head, self.buf = buf.split(b"\r\n\r\n", 1)
        if b" 101 " not in head.split(b"\r\n", 1)[0]:
            raise RuntimeError("WebSocket 握手被拒绝")

    def _frame(self, opcode, data):
        mask = os.urandom(4)
        header = bytearray([0x80 | opcode])
        n = len(data)
        if n < 126:
            header.append(0x80 | n)
        elif n < 65536:
            header.append(0x80 | 126)
            header += struct.pack("!H", n)
        else:
            header.append(0x80 | 127)
            header += struct.pack("!Q", n)
        header += mask
        masked = bytes(b ^ mask[i % 4] for i, b in enumerate(data))
        self.sock.sendall(bytes(header) + masked)

    def _read_exact(self, n):
        while len(self.buf) < n:
            chunk = self.sock.recv(65536)
            if not chunk:
                raise RuntimeError("WebSocket 连接关闭")
            self.buf += chunk
        out, self.buf = self.buf[:n], self.buf[n:]
        return out

    def recv(self):
        while True:
            b1, b2 = self._read_exact(2)
            opcode = b1 & 0x0F
            length = b2 & 0x7F
            if length == 126:
                length = struct.unpack("!H", self._read_exact(2))[0]
            elif length == 127:
                length = struct.unpack("!Q", self._read_exact(8))[0]
            mask = self._read_exact(4) if (b2 & 0x80) else None
            payload = self._read_exact(length)
            if mask:
                payload = bytes(b ^ mask[i % 4] for i, b in enumerate(payload))
            if opcode == 0x9:  # ping
                self._frame(0xA, payload)
                continue
            if opcode == 0x8:
                raise RuntimeError("WebSocket 已关闭")
            if opcode in (0x1, 0x2):
                return json.loads(payload.decode("utf-8"))

    def evaluate(self, expression):
        self._frame(0x1, json.dumps({"id": 1, "method": "Runtime.evaluate", "params": {
            "expression": expression, "returnByValue": True, "awaitPromise": True,
        }}, ensure_ascii=False).encode("utf-8"))
        while True:
            msg = self.recv()
            if msg.get("id") != 1:
                continue
            if "error" in msg:
                raise RuntimeError(str(msg["error"]))
            res = msg.get("result", {})
            if res.get("exceptionDetails"):
                raise RuntimeError("页面执行失败")
            return res.get("result", {}).get("value") or {}


def find_login_page(targets):
    for t in targets:
        if t.get("type") != "page":
            continue
        url = t.get("url") or ""
        try:
            host = (urllib.parse.urlparse(url).hostname or "").lower()
        except ValueError:
            continue
        if host == "github.com" or host.endswith(".github.com"):
            if "/login" in url or "/session" in url or url.rstrip("/") == "https://github.com":
                return t
    return None


def build_js(username, password, submit):
    u = json.dumps(username, ensure_ascii=False).replace("\u2028", "\\u2028").replace("\u2029", "\\u2029")
    p = json.dumps(password, ensure_ascii=False).replace("\u2028", "\\u2028").replace("\u2029", "\\u2029")
    s = "true" if submit else "false"
    return f"""(() => {{
  const u = document.querySelector('#login_field, input[name="login"], input[autocomplete="username"]');
  const p = document.querySelector('#password, input[name="password"], input[autocomplete="current-password"]');
  if (!u || !p) return {{ ok: false, detail: '当前页面不是 GitHub 登录页，请先点 Sign in 进入登录页' }};
  const setVal = (el, v) => {{
    const proto = el.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
    Object.getOwnPropertyDescriptor(proto, 'value').set.call(el, v);
    el.dispatchEvent(new Event('input', {{ bubbles: true }}));
    el.dispatchEvent(new Event('change', {{ bubbles: true }}));
  }};
  setVal(u, {u});
  setVal(p, {p});
  if ({s}) {{
    const form = document.querySelector('form[action="/session"]') || u.form;
    if (!form) return {{ ok: false, detail: '未找到登录表单，已填入账号密码，请手动点 Sign in' }};
    if (typeof form.requestSubmit === 'function') form.requestSubmit();
    else form.submit();
    return {{ ok: true, detail: '已填入账号密码并提交登录' }};
  }}
  return {{ ok: true, detail: '已填入账号密码，请点 Sign in 登录' }};
}})()"""


def main():
    try:
        data = json.loads(sys.stdin.read())
    except Exception:
        emit({"ok": False, "detail": "一键登录请求格式错误"}, 1)
    username = str(data.get("username") or "")
    password = str(data.get("password") or "")
    submit = bool(data.get("submit"))
    try:
        port = int(data.get("port") or 9222)
    except (TypeError, ValueError):
        port = 9222
    if not username or not password:
        emit({"ok": False, "detail": "该账号未保存密码，请先在 GitHub 设置里填写账号密码"}, 1)
    try:
        targets = http_json(port, "/json/list")
        page = find_login_page(targets)
        if not page or not page.get("webSocketDebuggerUrl"):
            emit({"ok": False, "detail": "当前未打开 GitHub 登录页，请先点 Sign in 进入登录页"}, 1)
        cdp = CdpClient(page["webSocketDebuggerUrl"], f"http://127.0.0.1:{port}")
        result = cdp.evaluate(build_js(username, password, submit))
        emit(result if result.get("ok") is False else {"ok": True, "detail": str(result.get("detail") or "已完成")}, 0 if result.get("ok") else 1)
    except Exception as e:
        # 只回传错误类别，绝不拼接 stdin 凭据
        emit({"ok": False, "detail": f"一键填入失败：{type(e).__name__}"}, 1)


if __name__ == "__main__":
    main()
