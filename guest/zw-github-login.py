#!/usr/bin/env python3
"""GitHub 登录页一键填入 / 一键登录 / 双因子验证码 / 登录态探测 / 原生多账号切换（仅容器回环 CDP，stdin 传入凭据）。

契约：stdin 为 JSON
  {"action": "fill"|"probe"|"open-login", "username": "...", "password": "...", "submit": false|true,
   "otp": "123456"|"", "switchAccount": false|true, "port": 9222}
  action 缺省 = "fill"（填账号密码）；"probe" 探测 GitHub 页面登录态；"open-login" 打开登录页。
  switchAccount=true：走 GitHub 原生多账号机制——优先头像菜单里的账号切换器免密切换已存会话；
  目标账号尚未在浏览器登录时，导航 /login?add_account=1 填表登录并保留现有会话，绝不调用 github.com/logout。
  otp 提交（otp_only）时忽略 switchAccount，不打断验证流程。
stdout 为 JSON {"ok": bool, "needsOtp": bool?, "detail": "..."}。
submit=true 时若页面跳到 GitHub 双因子验证（Google Authenticator / TOTP），
带 otp 则自动填入并提交；不带 otp 则返回 needsOtp=true 让前端弹框要求手动输入。
安全红线：凭据从 stdin 读取，绝不进命令行参数、环境变量、日志或错误文本。
"""

import base64
import json
import os
import socket
import struct
import sys
import time
import urllib.parse
import urllib.request

OTP_SELECTOR = 'input[name="app_otp"], #app_otp, input[name="otp"], input[autocomplete="one-time-code"]'
# GitHub 原生「添加/切换账号」入口：显示登录表单且保留现有会话（普通 /login 在已登录态会直接重定向首页）
ADD_ACCOUNT_URL = "https://github.com/login?add_account=1&return_to=https%3A%2F%2Fgithub.com%2F"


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

    def navigate(self, url):
        self._frame(0x1, json.dumps({"id": 2, "method": "Page.navigate", "params": {"url": url}},
                                    ensure_ascii=False).encode("utf-8"))
        while True:
            msg = self.recv()
            if msg.get("id") != 2:
                continue
            if "error" in msg:
                raise RuntimeError(str(msg["error"]))
            return msg.get("result", {})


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
            if any(k in url for k in ("/login", "/session", "two-factor")) or url.rstrip("/") == "https://github.com":
                return t
    return None


def find_github_tab(targets):
    """任意 github.com 页面标签（不限登录页），供登录态探测与打开登录页使用。"""
    for t in targets:
        if t.get("type") != "page" or not t.get("webSocketDebuggerUrl"):
            continue
        url = t.get("url") or ""
        try:
            host = (urllib.parse.urlparse(url).hostname or "").lower()
        except ValueError:
            continue
        if host == "github.com" or host.endswith(".github.com"):
            return t
    return None


LOGIN_STATE_JS = """(() => {
  const m = document.querySelector('meta[name="user-login"]');
  const u = ((m && m.getAttribute('content')) || '').trim();
  return { loggedIn: !!u, user: u, url: location.href,
           loginPage: /\\/(login|session)(\\/|$)|two-factor/.test(location.href) };
})()"""

# GitHub 原生账号切换：点头像菜单 → 点「Switch account」→ 在弹层里找目标账号并点击。
# 全程不登出当前会话；命中即免密切换，未命中由调用方回退到 /login?add_account=1 填表。
SWITCH_ACCOUNT_JS = """(async () => {
  const target = __TARGET__.toLowerCase();
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const avatar = document.querySelector('button[data-login][aria-haspopup="menu"]');
  if (!avatar) return { ok: false, reason: 'no-avatar' };
  avatar.click();
  let switcher = null;
  for (let i = 0; i < 12; i++) {
    await sleep(150);
    switcher = document.querySelector('[data-telemetry-action="global.user_menu.open_account_switcher"]');
    if (switcher) break;
  }
  if (!switcher) return { ok: false, reason: 'no-switcher' };
  switcher.click();
  for (let i = 0; i < 16; i++) {
    await sleep(150);
    const items = Array.from(document.querySelectorAll('[role="menuitem"], [role="option"], button, a'));
    const visible = items.filter((el) => el.offsetParent !== null);
    // 优先按 data-login 精确匹配（GitHub 切换器项常带该属性）
    let hit = visible.find((el) => (el.getAttribute('data-login') || '').toLowerCase() === target);
    if (!hit) {
      hit = visible.find((el) => {
        const t = (el.textContent || '').trim().toLowerCase();
        return (t === target || t.startsWith(target + ' ') || t.includes('@' + target)) &&
          !/sign out|logout|profile|settings|switch account/i.test(t);
      });
    }
    if (hit) {
      hit.click();
      return { ok: true, clicked: (hit.textContent || '').trim().slice(0, 80) };
    }
  }
  return { ok: false, reason: 'target-not-in-switcher' };
})()"""


def js_literal(s):
    return json.dumps(s, ensure_ascii=False).replace("\u2028", "\\u2028").replace("\u2029", "\\u2029")


def build_switch_js(username):
    return SWITCH_ACCOUNT_JS.replace("__TARGET__", js_literal(username))


def build_js(username, password, submit, otp_selector):
    u = js_literal(username)
    p = js_literal(password)
    s = "true" if submit else "false"
    o = js_literal(otp_selector)
    return f"""(() => {{
  const otpSel = {o};
  const setVal = (el, v) => {{
    const proto = el.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
    Object.getOwnPropertyDescriptor(proto, 'value').set.call(el, v);
    el.dispatchEvent(new Event('input', {{ bubbles: true }}));
    el.dispatchEvent(new Event('change', {{ bubbles: true }}));
  }};
  const u = document.querySelector('#login_field, input[name="login"], input[autocomplete="username"]');
  const p = document.querySelector('#password, input[name="password"], input[autocomplete="current-password"]');
  if (!u || !p) {{
    if (document.querySelector(otpSel)) return {{ ok: false, needsOtp: true, detail: '需要双因子验证码，请输入 Google Authenticator 的 6 位码' }};
    return {{ ok: false, detail: '当前页面不是 GitHub 登录页，请先点 Sign in 进入登录页' }};
  }}
  setVal(u, {u});
  setVal(p, {p});
  if ({s}) {{
    const form = document.querySelector('form[action*="/session"]') || u.form;
    if (!form) return {{ ok: false, detail: '未找到登录表单，已填入账号密码，请手动点 Sign in' }};
    if (typeof form.requestSubmit === 'function') form.requestSubmit();
    else form.submit();
    return {{ ok: true, phase: 'submitted', detail: '已填入账号密码并提交登录' }};
  }}
  return {{ ok: true, detail: '已填入账号密码，请点 Sign in 登录' }};
}})()"""


def build_otp_js(otp, otp_selector):
    o = js_literal(otp_selector)
    code = js_literal(otp)
    return f"""(() => {{
  const el = document.querySelector({o});
  if (!el) return {{ ok: true, url: location.href, detail: '已填入账号密码并提交登录' }};
  if (!{code}) return {{ ok: false, needsOtp: true, detail: '需要双因子验证码，请输入 Google Authenticator 的 6 位码' }};
  const proto = el.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
  Object.getOwnPropertyDescriptor(proto, 'value').set.call(el, {code});
  el.dispatchEvent(new Event('input', {{ bubbles: true }}));
  el.dispatchEvent(new Event('change', {{ bubbles: true }}));
  const form = el.form || document.querySelector('form[action*="two-factor"], form[action*="verified-device"]');
  if (!form) return {{ ok: false, detail: '未找到双因子验证表单，已填入验证码，请手动点 Verify' }};
  if (typeof form.requestSubmit === 'function') form.requestSubmit();
  else form.submit();
  return {{ ok: true, detail: '已填入账号密码与双因子验证码并提交登录' }};
}})()"""


def main():
    try:
        data = json.loads(sys.stdin.read())
    except Exception:
        emit({"ok": False, "detail": "一键登录请求格式错误"}, 1)
    action = str(data.get("action") or "fill").strip().lower()
    try:
        port = int(data.get("port") or 9222)
    except (TypeError, ValueError):
        port = 9222

    # —— 登录态探测 / 打开登录页：无需凭据 ——
    if action in ("probe", "open-login"):
        try:
            targets = http_json(port, "/json/list")
            tab = find_github_tab(targets)
            if action == "probe":
                if not tab:
                    emit({"ok": True, "loggedIn": False, "user": "", "url": "", "loginPage": False,
                          "hasGithubTab": False, "detail": "未打开 GitHub 页面"})
                state = CdpClient(tab["webSocketDebuggerUrl"], f"http://127.0.0.1:{port}").evaluate(LOGIN_STATE_JS)
                state.setdefault("loggedIn", False)
                state.setdefault("user", "")
                state["hasGithubTab"] = True
                state["ok"] = True
                emit(state)
            # open-login：已登录时走 add_account=1（普通 /login 会重定向首页），否则普通登录页
            login_url = "https://github.com/login"
            if tab:
                cdp = CdpClient(tab["webSocketDebuggerUrl"], f"http://127.0.0.1:{port}")
                st = cdp.evaluate(LOGIN_STATE_JS)
                if st.get("loggedIn"):
                    login_url = ADD_ACCOUNT_URL
                cdp.navigate(login_url)
            else:
                req = urllib.request.Request(
                    f"http://127.0.0.1:{port}/json/new?{urllib.parse.quote(login_url, safe='')}", method="PUT")
                opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
                with opener.open(req, timeout=5) as r:
                    r.read()
            emit({"ok": True, "detail": "已打开 GitHub 登录页，可一键填入账号密码"})
        except Exception as e:
            emit({"ok": False, "detail": f"{action} 失败：{type(e).__name__}"}, 1)

    username = "".join(ch for ch in str(data.get("username") or "") if ch.isprintable())
    password = "".join(ch for ch in str(data.get("password") or "") if ch.isprintable())
    otp = "".join(ch for ch in str(data.get("otp") or "") if ch.isascii() and ch.isalnum())[:16]
    submit = bool(data.get("submit")) or bool(otp)
    otp_only = bool(otp) and not username and not password
    if not otp_only and (not username or not password):
        emit({"ok": False, "detail": "该账号未保存密码，请先在 GitHub 设置里填写账号密码"}, 1)

    # —— 多账号切换：优先 GitHub 头像菜单账号切换器；未命中则 add_account=1 填表（保留当前会话，绝不登出）——
    switch_account = (bool(data.get("switchAccount")) or bool(data.get("logoutFirst"))) and not otp_only
    if switch_account:
        try:
            t0 = http_json(port, "/json/list")
            tab0 = find_github_tab(t0)
            if tab0 and tab0.get("webSocketDebuggerUrl"):
                c0 = CdpClient(tab0["webSocketDebuggerUrl"], f"http://127.0.0.1:{port}")
                st = c0.evaluate(LOGIN_STATE_JS)
                if st.get("loggedIn"):
                    sw = c0.evaluate(build_switch_js(username))
                    if sw.get("ok"):
                        time.sleep(1.5)
                        st2 = c0.evaluate(LOGIN_STATE_JS)
                        if (st2.get("user") or "").lower() == username.lower():
                            emit({"ok": True, "detail": f"已通过 GitHub 账号切换器免密切换到 {username}"})
                    # 目标账号不在浏览器已存会话中：原生 add_account=1 保留当前会话并显示登录表单
                    c0.navigate(ADD_ACCOUNT_URL)
                    time.sleep(1.2)
        except Exception:
            # 切换链路异常不阻断：继续走登录表单流程
            pass
    try:
        targets = http_json(port, "/json/list")
        page = find_login_page(targets)
        if not page or not page.get("webSocketDebuggerUrl"):
            emit({"ok": False, "detail": "当前未打开 GitHub 登录页，请先点 Sign in 进入登录页"}, 1)
        cdp = CdpClient(page["webSocketDebuggerUrl"], f"http://127.0.0.1:{port}")
        if otp_only:
            result = cdp.evaluate(build_otp_js(otp, OTP_SELECTOR))
        else:
            result = cdp.evaluate(build_js(username, password, submit, OTP_SELECTOR))
            if result.get("ok") and result.get("phase") == "submitted":
                # 等待登录表单提交后的页面跳转，再检测是否出现 2FA 输入框
                for _ in range(5):
                    time.sleep(0.6)
                    result = cdp.evaluate(build_otp_js(otp, OTP_SELECTOR))
                    if result.get("needsOtp") or result.get("ok") is False:
                        break
                    url = str(result.get("url") or "")
                    if "/session" not in url and "/login" not in url:
                        break
        if result.get("needsOtp"):
            emit({"ok": False, "needsOtp": True, "detail": str(result.get("detail") or "请输入双因子验证码")}, 0)
        emit(result if result.get("ok") is False else {"ok": True, "detail": str(result.get("detail") or "已完成")},
             0 if result.get("ok") else 1)
    except Exception as e:
        # 只回传错误类别，绝不拼接 stdin 凭据
        emit({"ok": False, "detail": f"一键填入失败：{type(e).__name__}"}, 1)


if __name__ == "__main__":
    main()
