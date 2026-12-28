#!/usr/bin/env python3
"""WorkBuddy 文件一键插入对话框（仅容器回环 CDP，stdin 传入容器内绝对路径）。

契约：stdin 为 JSON
  {"paths": ["/config/Desktop/a.png", ...], "port": 9223}
stdout 为 JSON {"ok": bool, "detail": "..."}。

两条链路（依次兜底）：
1) 页面已有常驻 <input type=file>：DOM.setFileInputFiles 挂文件 → 派发 change。
2) 页面无常驻 input（WorkBuddy 实测如此）：CDP 合成拖放——
   Input.setInterceptDrags + Input.dispatchDragEvent（dragEnter/dragOver/drop），
   DragData.files 携带容器内绝对路径，编辑器（Slate，data-chat-input-drop 容器）
   收到带真实 File 的 drop 事件后生成 resource_link 附件块。
   实机验证：drop 后编辑器出现 data-contentblock={type:resource_link,
   uri:file:///config/Desktop/wb-test.txt, blockStatus:completed}。
   注：附件菜单点击走 Electron 主进程原生对话框，Page.setInterceptFileChooserDialog
   拦不到 fileChooserOpened（实测），故不用菜单链路。

安全红线：路径只从 stdin 读取，不进命令行参数、环境变量或日志。
"""

import json
import os
import socket
import struct
import sys
import time
import base64
import urllib.parse
import urllib.request

MIME_BY_EXT = {
    ".png": "image/png", ".jpg": "image/jpeg", ".jpeg": "image/jpeg",
    ".gif": "image/gif", ".webp": "image/webp", ".bmp": "image/bmp",
    ".svg": "image/svg+xml", ".pdf": "application/pdf", ".txt": "text/plain",
    ".md": "text/markdown", ".csv": "text/csv", ".json": "application/json",
    ".doc": "application/msword",
    ".docx": "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    ".xls": "application/vnd.ms-excel",
    ".xlsx": "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    ".ppt": "application/vnd.ms-powerpoint",
    ".pptx": "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    ".zip": "application/zip", ".mp3": "audio/mpeg", ".mp4": "video/mp4",
}


def emit(obj, code=0):
    sys.stdout.write(json.dumps(obj, ensure_ascii=False) + "\n")
    sys.exit(code)


def http_json(port, path):
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    with opener.open(f"http://127.0.0.1:{port}{path}", timeout=5) as r:
        return json.loads(r.read().decode("utf-8"))


class CdpClient:
    """最小 WebSocket CDP 客户端（仅标准库），支持任意 method 与事件接收。"""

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

    def recv(self, timeout=None):
        if timeout is not None:
            self.sock.settimeout(timeout)
        try:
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
        except (socket.timeout, TimeoutError):
            return None
        finally:
            if timeout is not None:
                self.sock.settimeout(8)

    def call(self, method, params=None):
        """发送一条 CDP 命令并等待同 id 的响应（跳过事件帧）。"""
        self._id += 1
        mid = self._id
        self._frame(0x1, json.dumps({"id": mid, "method": method, "params": params or {}},
                                    ensure_ascii=False).encode("utf-8"))
        while True:
            msg = self.recv()
            if msg is None:
                raise RuntimeError(f"{method} 响应超时")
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
        return res.get("result", {}).get("value") or {}


def pick_workbuddy_tab(targets):
    """挑 WorkBuddy 主窗口页面标签：跳过 devtools/扩展页，取第一个可用的。"""
    for t in targets:
        if t.get("type") != "page" or not t.get("webSocketDebuggerUrl"):
            continue
        url = t.get("url") or ""
        if url.startswith(("devtools://", "chrome-extension://")):
            continue
        return t
    return None


FIND_EDITOR_JS = r"""(() => {
  const eds = [...document.querySelectorAll('[contenteditable="true"]')];
  const ed = eds.sort((a, b) => {
    const ra = a.getBoundingClientRect(), rb = b.getBoundingClientRect();
    return rb.width * rb.height - ra.width * ra.height;
  })[0];
  if (!ed) return JSON.stringify(null);
  const r = ed.getBoundingClientRect();
  return JSON.stringify({ x: r.x + r.width / 2, y: r.y + r.height / 2,
                          dropZone: !!ed.closest('[data-chat-input-drop]') });
})()"""

VERIFY_JS = r"""(() => {
  const ed = [...document.querySelectorAll('[contenteditable="true"]')][0];
  if (!ed) return JSON.stringify({ hit: false });
  const html = ed.innerHTML;
  const paths = %s;
  const hit = paths.filter(p => html.includes(p));
  return JSON.stringify({ hit, total: paths.length });
})()"""


def find_file_inputs(cdp):
    """页面上全部 <input type="file"> 的 (index, nodeId)。"""
    root = cdp.call("DOM.getDocument", {"depth": 30}).get("root", {})
    node_id = root.get("nodeId", 0)
    if not node_id:
        return []
    res = cdp.call("DOM.querySelectorAll", {"nodeId": node_id, "selector": 'input[type="file"]'})
    return [(i, nid) for i, nid in enumerate(res.get("nodeIds") or []) if nid]


def insert_via_existing_input(cdp, clean, names):
    inputs = find_file_inputs(cdp)
    if not inputs:
        return None
    idx, node_id = inputs[-1]
    cdp.call("DOM.setFileInputFiles", {"files": clean, "nodeId": node_id})
    js = f"""(() => {{
      const inputs = document.querySelectorAll('input[type="file"]');
      const el = inputs[{idx}];
      if (!el) return {{ ok: false, detail: '文件输入框已消失，请重试' }};
      el.dispatchEvent(new Event('input', {{ bubbles: true }}));
      el.dispatchEvent(new Event('change', {{ bubbles: true }}));
      return {{ ok: true }};
    }})()"""
    res = cdp.evaluate(js)
    if res.get("ok") is False:
        return {"ok": False, "detail": str(res.get("detail") or "插入失败，请重试")}
    return {"ok": True, "detail": f"已把 {names} 插入 WorkBuddy 对话框（{len(clean)} 个文件）"}


def _js_obj(v):
    """Runtime.evaluate 的返回值：容错解析 JSON 字符串 / 直接对象。"""
    if isinstance(v, str):
        try:
            return json.loads(v)
        except Exception:
            return {}
    return v if isinstance(v, dict) else {}


def insert_via_drag(cdp, clean, names):
    """CDP 合成拖放：DragData.files 携带路径，向编辑器 drop。"""
    ed = _js_obj(cdp.evaluate(FIND_EDITOR_JS))
    if not ed:
        return {"ok": False, "detail": "未找到输入框（请先进入对话页面再试）"}
    x, y = int(ed.get("x") or 0), int(ed.get("y") or 0)
    if not (x and y):
        return {"ok": False, "detail": "输入框位置异常（窗口可能最小化），请重试"}

    drag_data = {
        "items": [{
            "mimeType": MIME_BY_EXT.get(os.path.splitext(p)[1].lower(), "application/octet-stream"),
            "data": "", "title": os.path.basename(p), "baseURL": "",
        } for p in clean],
        "files": clean,
        "dragOperationsMask": 1,
    }
    try:
        cdp.call("Input.setInterceptDrags", {"enabled": True})
    except Exception:
        pass  # 老内核没有该命令时，dispatchDragEvent 仍可能可用
    try:
        cdp.call("Input.dispatchDragEvent", {"type": "dragEnter", "x": x, "y": y, "data": drag_data})
        time.sleep(0.2)
        cdp.call("Input.dispatchDragEvent", {"type": "dragOver", "x": x, "y": y, "data": drag_data})
        time.sleep(0.2)
        cdp.call("Input.dispatchDragEvent", {"type": "drop", "x": x, "y": y, "data": drag_data})
    finally:
        try:
            cdp.call("Input.setInterceptDrags", {"enabled": False})
        except Exception:
            pass

    # 校验：编辑器里出现引用这些路径的附件块（resource_link contentblock）
    verify = VERIFY_JS % json.dumps(clean, ensure_ascii=False)
    deadline = time.time() + 5
    last = {}
    while time.time() < deadline:
        try:
            last = _js_obj(cdp.evaluate(verify))
        except Exception:
            last = {}
        if last.get("hit"):
            return {"ok": True,
                    "detail": f"已把 {names} 插入 WorkBuddy 对话框（{len(clean)} 个文件）"}
        time.sleep(0.5)
    return {"ok": False,
            "detail": "已向输入框投递文件但未生成附件（请确认处于对话输入页），请手动重试一次"}


def main():
    try:
        data = json.loads(sys.stdin.read())
    except Exception:
        emit({"ok": False, "detail": "文件插入请求格式错误"}, 1)
    try:
        port = int(data.get("port") or 9223)
    except (TypeError, ValueError):
        port = 9223
    clean = []
    for p in data.get("paths") or []:
        p = str(p or "").strip()
        if not p.startswith("/"):
            emit({"ok": False, "detail": "路径必须是容器内绝对路径"}, 1)
        clean.append(p)
    if not clean:
        emit({"ok": False, "detail": "未提供要插入的文件路径"}, 1)
    if len(clean) > 10:
        emit({"ok": False, "detail": "一次最多插入 10 个文件"}, 1)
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
    names = "、".join(os.path.basename(p) for p in clean)
    try:
        cdp = CdpClient(tab["webSocketDebuggerUrl"], f"http://127.0.0.1:{port}")
        result = insert_via_existing_input(cdp, clean, names)
        if result is None:
            result = insert_via_drag(cdp, clean, names)
        emit(result, 0 if result.get("ok") else 1)
    except Exception as e:
        emit({"ok": False, "detail": f"文件插入失败：{type(e).__name__}"}, 1)


if __name__ == "__main__":
    main()
