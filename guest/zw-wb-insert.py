#!/usr/bin/env python3
"""WorkBuddy 文件一键插入对话框（仅容器回环 CDP，stdin 传入容器内绝对路径）。

契约：stdin 为 JSON
  {"paths": ["/config/Desktop/a.png", ...], "port": 9223}
stdout 为 JSON {"ok": bool, "detail": "..."}。

原理：WorkBuddy（Electron）以 --remote-debugging-port=9223 启动后，通过 CDP
DOM.getDocument + DOM.querySelectorAll 找聊天输入区的 <input type="file">，
DOM.setFileInputFiles 直接把容器内文件挂上去，再派发 change 事件让前端
按「选择了附件」处理——等价于用户点附件按钮选文件，但不依赖剪贴板
（WorkBuddy 容器内无 xclip/xsel，剪贴板方案不可用）。

安全红线：路径只从 stdin 读取，不进命令行参数、环境变量或日志。
"""

import json
import os
import socket
import struct
import sys
import base64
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
    """最小 WebSocket CDP 客户端（仅标准库），支持任意 method 的 id 配对。"""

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
        self._id = 0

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

    def call(self, method, params=None):
        """发送一条 CDP 命令并等待同 id 的响应（忽略事件帧）。"""
        self._id += 1
        mid = self._id
        self._frame(0x1, json.dumps({"id": mid, "method": method, "params": params or {}},
                                    ensure_ascii=False).encode("utf-8"))
        while True:
            msg = self.recv()
            if msg.get("id") != mid:
                continue
            if "error" in msg:
                raise RuntimeError(f"{method}: {msg['error'].get('message', msg['error'])}")
            return msg.get("result", {})

    def evaluate(self, expression):
        res = self.call("Runtime.evaluate", {
            "expression": expression, "returnByValue": True, "awaitPromise": True,
        })
        if res.get("exceptionDetails"):
            raise RuntimeError("页面执行失败")
        return res.get("result", {}).get("value")


def pick_workbuddy_tab(targets):
    """挑 WorkBuddy 主窗口页面标签：优先正式页面（非 devtools/扩展），取第一个可用的。"""
    for t in targets:
        if t.get("type") != "page" or not t.get("webSocketDebuggerUrl"):
            continue
        url = t.get("url") or ""
        if url.startswith(("devtools://", "chrome-extension://")):
            continue
        return t
    return None


def find_file_inputs(cdp):
    """返回 [(index, backendNodeId)]：页面上全部 <input type="file"> 的后端节点。"""
    root = cdp.call("DOM.getDocument", {"depth": 30}).get("root", {})
    node_id = root.get("nodeId", 0)
    if not node_id:
        return []
    res = cdp.call("DOM.querySelectorAll", {"nodeId": node_id, "selector": 'input[type="file"]'})
    return [(i, nid) for i, nid in enumerate(res.get("nodeIds") or []) if nid]


def main():
    try:
        data = json.loads(sys.stdin.read())
    except Exception:
        emit({"ok": False, "detail": "文件插入请求格式错误"}, 1)
    try:
        port = int(data.get("port") or 9223)
    except (TypeError, ValueError):
        port = 9223
    paths = data.get("paths") or []
    clean = []
    for p in paths:
        p = str(p or "").strip()
        if not p.startswith("/"):
            emit({"ok": False, "detail": f"路径必须是容器内绝对路径（忽略：非绝对路径）"}, 1)
        clean.append(p)
    if not clean:
        emit({"ok": False, "detail": "未提供要插入的文件路径"}, 1)
    # 容器内先校验文件存在，错误信息更友好
    for p in clean:
        if not os.path.isfile(p):
            emit({"ok": False, "detail": f"文件不存在：{os.path.basename(p)}"}, 1)

    try:
        targets = http_json(port, "/json/list")
    except Exception:
        emit({"ok": False, "detail": "WorkBuddy 调试端口不可用（应用可能未运行或为旧版本，请重启应用后再试）"}, 1)
    tab = pick_workbuddy_tab(targets)
    if not tab:
        emit({"ok": False, "detail": "未找到 WorkBuddy 窗口，请打开应用后再试"}, 1)
    try:
        cdp = CdpClient(tab["webSocketDebuggerUrl"], f"http://127.0.0.1:{port}")
        inputs = find_file_inputs(cdp)
        if not inputs:
            emit({"ok": False,
                  "detail": "页面里没有文件选择框（input[type=file]）：请先点一次 WorkBuddy 对话框的附件按钮唤出文件选择，或确认已停在聊天页"}, 1)
        # 选最后一个（通常最靠近当前会话 UI）；把容器路径挂到该 input 上
        idx, node_id = inputs[-1]
        cdp.call("DOM.setFileInputFiles", {"files": clean, "nodeId": node_id})
        # 派发 change / input 事件，让 WorkBuddy 前端按「已选附件」处理
        js = f"""(() => {{
          const inputs = document.querySelectorAll('input[type="file"]');
          const el = inputs[{idx}];
          if (!el) return {{ ok: false, detail: '文件输入框已消失，请重试' }};
          el.dispatchEvent(new Event('input', {{ bubbles: true }}));
          el.dispatchEvent(new Event('change', {{ bubbles: true }}));
          return {{ ok: true, count: inputs.length }};
        }})()"""
        res = cdp.evaluate(js) or {}
        if res.get("ok") is False:
            emit({"ok": False, "detail": str(res.get("detail") or "插入失败，请重试")}, 1)
        names = "、".join(os.path.basename(p) for p in clean)
        emit({"ok": True, "detail": f"已把 {names} 插入 WorkBuddy 对话框（{len(clean)} 个文件）"})
    except Exception as e:
        emit({"ok": False, "detail": f"文件插入失败：{type(e).__name__}"}, 1)


if __name__ == "__main__":
    main()
