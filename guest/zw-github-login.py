#!/usr/bin/env python3
"""GitHub 登录页一键填入 / 一键登录 / 双因子验证码 / 登录态探测 / 原生免密切换 / 登出当前账号（仅容器回环 CDP，stdin 传入凭据）。

契约：stdin 为 JSON
  {"action": "fill"|"probe"|"open-login"|"logout", "username": "...", "password": "...", "submit": false|true,
   "otp": "123456"|"", "switchAccount": false|true, "targetUser": "真实GitHub用户名", "port": 9222}
  action 缺省 = "fill"；"probe" 探测登录态；"open-login" 仅打开登录页；"logout" 登出当前活动账号。
  fill：自动确保 GitHub 登录页已打开（无需先手动点「打开登录页」），再填入账号密码；
        submit=true 提交后探测真实 GitHub 用户名经 user 字段回传，供后端绑定到账号记录。
        用户名探测只在「已离开登录/验证页且连续两次读到同一用户名」后才回传，
        避免读到提交前旧文档的旧会话用户名（曾导致新账号被错绑成上一个账号的用户名）。
  switchAccount=true：严格走 GitHub 头像菜单账号切换器免密切换，按 targetUser（登录后绑定的真实
        用户名，缺省回退 username）匹配；绝不填表、绝不输入账号密码、绝不调用 github.com/logout。
        目标不在浏览器已存会话时返回 noSavedSession 与可切换账号列表，由前端自动走 add_account 页填表登录切换。
  otp 提交（otp_only）时忽略 switchAccount，不打断验证流程。
stdout 为 JSON {"ok": bool, "needsOtp": bool?, "user": "...", "detail": "..."}。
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
LOGIN_URL = "https://github.com/login"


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
  // 用 pathname 判断登录/验证页：/login?add_account=1 也是登录表单页，
  // 若只看 href 正则会漏判，导致 wait_stable_user 把旧会话用户名错绑到新账号。
  return { loggedIn: !!u, user: u, url: location.href,
           loginPage: /^\\/(login|session)(\\/|$)|two-factor/.test(location.pathname) };
})()"""

# GitHub 原生账号切换：点头像菜单 → 点「Switch account」→ 在弹层里找目标账号并点击。
# 全程不登出当前会话、绝不填表输密码；命中即免密切换，未命中收集切换器可见账号列表供提示。
SWITCH_ACCOUNT_JS = """(async () => {
  const target = (__TARGET__ || '').trim().toLowerCase();
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const avatar = document.querySelector('button[data-login][aria-haspopup="menu"]');
  if (!avatar) return { ok: false, reason: 'no-avatar', available: [] };
  const current = (avatar.getAttribute('data-login') || '').trim().toLowerCase();
  avatar.click();
  let switcher = null;
  for (let i = 0; i < 12; i++) {
    await sleep(150);
    switcher = document.querySelector('[data-telemetry-action="global.user_menu.open_account_switcher"]');
    if (switcher) break;
  }
  if (!switcher) return { ok: false, reason: 'no-switcher', available: [] };
  switcher.click();
  // GitHub 账号切换器菜单项精确选择器（实测带该 telemetry 标记，文本即真实 GitHub 用户名）
  const CHOICE = '[data-telemetry-action="global.user_menu.switch_account"]';
  for (let i = 0; i < 16; i++) {
    await sleep(150);
    const items = Array.from(document.querySelectorAll(CHOICE)).filter((el) => el.offsetParent !== null);
    const names = items.map((el) => {
      const dl = (el.getAttribute('data-login') || '').trim();
      const t = (el.textContent || '').trim().split(/[\\s@]/)[0];
      return (dl || t || '').toLowerCase();
    }).filter(Boolean);
    if (current) names.push(current);
    const available = Array.from(new Set(names)).slice(0, 20);
    const hit = items.find((el) => {
      const dl = (el.getAttribute('data-login') || '').trim().toLowerCase();
      const t = (el.textContent || '').trim().toLowerCase();
      return (dl && dl === target) || t === target || t.startsWith(target + ' ') || t.includes('@' + target);
    });
    if (hit) {
      hit.click();
      return { ok: true, clicked: (hit.textContent || hit.getAttribute('data-login') || '').trim().slice(0, 80), available };
    }
    if (items.length > 0 && i >= 3) return { ok: false, reason: 'target-not-in-switcher', available };
    if (i === 15) return { ok: false, reason: 'target-not-in-switcher', available };
  }
  return { ok: false, reason: 'target-not-in-switcher', available: [] };
})()"""

FORM_READY_JS = """(() => !!(document.querySelector('#login_field, input[name="login"], input[autocomplete="username"]')
  && document.querySelector('#password, input[name="password"], input[autocomplete="current-password"]')))()"""

# 登出确认页：GitHub /logout 展示「Are you sure you want to sign out?」，表单内只有 Sign out 提交按钮
LOGOUT_URL = "https://github.com/logout"
LOGOUT_CONFIRM_JS = """(() => {
  const form = document.querySelector('form[action*="logout"]');
  if (!form) return { ok: false, reason: 'no-confirm-form', url: location.href };
  const btn = form.querySelector('button[type="submit"], input[type="submit"], button');
  if (!btn) return { ok: false, reason: 'no-confirm-button' };
  btn.click();
  return { ok: true };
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


def ensure_login_page(port):
    """自动确保 GitHub 登录页已打开：有 github 标签原地导航，无标签新开。已登录态走 add_account=1 保留会话。
    返回登录页 tab（含 webSocketDebuggerUrl）。"""
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    targets = http_json(port, "/json/list")
    tab = find_github_tab(targets)
    if tab and tab.get("webSocketDebuggerUrl"):
        cdp = CdpClient(tab["webSocketDebuggerUrl"], f"http://127.0.0.1:{port}")
        try:
            st = cdp.evaluate(LOGIN_STATE_JS)
        except Exception:
            st = {}
        url = ADD_ACCOUNT_URL if st.get("loggedIn") else LOGIN_URL
        cdp.navigate(url)
        for _ in range(10):
            time.sleep(0.5)
            try:
                if cdp.evaluate(FORM_READY_JS):
                    break
            except Exception:
                break
        return find_login_page(http_json(port, "/json/list")) or tab
    req = urllib.request.Request(
        f"http://127.0.0.1:{port}/json/new?{urllib.parse.quote(LOGIN_URL, safe='')}", method="PUT")
    with opener.open(req, timeout=5) as r:
        r.read()
    for _ in range(10):
        time.sleep(0.5)
        page = find_login_page(http_json(port, "/json/list"))
        if page and page.get("webSocketDebuggerUrl"):
            return page
    return None


def wait_stable_user(cdp, tries=20, delay=0.6):
    """等待页面离开登录/验证页后，连续两次读到同一 meta[user-login] 才返回该用户名。
    修复新账号被错绑成上一个账号用户名的根因：提交后立刻轮询时页面还停在旧文档
    （登录页或提交前快照），meta[user-login] 仍是旧会话的用户名。"""
    prev = ""
    stable = 0
    for _ in range(tries):
        time.sleep(delay)
        try:
            st = cdp.evaluate(LOGIN_STATE_JS)
        except Exception:
            continue
        if st.get("loginPage"):
            stable = 0
            continue
        u = str(st.get("user") or "")
        if not u:
            stable = 0
            continue
        if u == prev:
            stable += 1
        else:
            stable = 1
        prev = u
        if stable >= 2:
            return u
    return ""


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
            ensure_login_page(port)
            emit({"ok": True, "detail": "已打开 GitHub 登录页，可一键填入账号密码或手动输入"})
        except Exception as e:
            emit({"ok": False, "detail": f"{action} 失败：{type(e).__name__}"}, 1)

    # —— 登出当前活动账号：与 GitHub 原生「Sign out」一致（确认页点 Sign out）；
    #    其他已存会话保留在浏览器账号切换器中，可随时免密切换回来 ——
    if action == "logout":
        try:
            targets = http_json(port, "/json/list")
            tab = find_github_tab(targets)
            if not tab or not tab.get("webSocketDebuggerUrl"):
                emit({"ok": False, "detail": "未打开 GitHub 页面，无法登出"})
            c = CdpClient(tab["webSocketDebuggerUrl"], f"http://127.0.0.1:{port}")
            st = c.evaluate(LOGIN_STATE_JS)
            if not st.get("loggedIn"):
                emit({"ok": True, "detail": "GitHub 当前未登录，无需登出"})
            c.navigate(LOGOUT_URL)
            clicked = False
            for _ in range(12):
                time.sleep(0.5)
                try:
                    r = c.evaluate(LOGOUT_CONFIRM_JS)
                except Exception:
                    continue
                if r.get("ok"):
                    clicked = True
                    break
            # 点击确认后轮询会话是否结束；若 /logout 直接登出（无确认页）也会在这里命中
            for _ in range(12):
                time.sleep(0.5)
                try:
                    st2 = c.evaluate(LOGIN_STATE_JS)
                except Exception:
                    continue
                if not st2.get("loggedIn"):
                    emit({"ok": True, "detail": "已登出当前 GitHub 账号（其他已存会话保留，可随时切换回来）"})
            emit({"ok": False, "detail": "登出未完成，请在浏览器页面手动点击 Sign out 确认"})
        except Exception as e:
            emit({"ok": False, "detail": f"登出失败：{type(e).__name__}"}, 1)

    username = "".join(ch for ch in str(data.get("username") or "") if ch.isprintable())
    password = "".join(ch for ch in str(data.get("password") or "") if ch.isprintable())
    target_user = "".join(ch for ch in str(data.get("targetUser") or "") if ch.isprintable())
    otp = "".join(ch for ch in str(data.get("otp") or "") if ch.isascii() and ch.isalnum())[:16]
    submit = bool(data.get("submit")) or bool(otp)
    otp_only = bool(otp) and not username and not password

    # —— 多账号切换：严格走 GitHub 头像菜单账号切换器免密切换，绝不填表、绝不输密码、绝不登出 ——
    switch_account = (bool(data.get("switchAccount")) or bool(data.get("logoutFirst"))) and not otp_only
    if switch_account:
        target = (target_user or username).strip().lower()
        try:
            t0 = http_json(port, "/json/list")
            tab0 = find_github_tab(t0)
            if not tab0 or not tab0.get("webSocketDebuggerUrl"):
                emit({"ok": False, "noSavedSession": True, "available": [],
                      "detail": "当前未打开 GitHub 页面，无法切换账号"})
            c0 = CdpClient(tab0["webSocketDebuggerUrl"], f"http://127.0.0.1:{port}")
            st = c0.evaluate(LOGIN_STATE_JS)
            if not st.get("loggedIn"):
                emit({"ok": False, "noSavedSession": True, "available": [],
                      "detail": "GitHub 当前未登录，请先登录一次再切换账号"})
            sw = c0.evaluate(build_switch_js(target))
            if sw.get("ok"):
                # 稳定探测切换后的真实用户名（页面重载期间读到旧会话用户名的竞态同前述根因）
                actual = wait_stable_user(c0, tries=15, delay=0.6)
                mismatch = "" if (not actual or actual.lower() == target) else f"（注意：当前会话用户为 {actual}，与目标 {target} 不一致）"
                emit({"ok": True, "switched": True, "user": actual,
                      "detail": f"已通过 GitHub 头像切换器免密切换到 {actual or target}（无需输入密码）{mismatch}"})
            avail = sw.get("available") or []
            hint = ("；当前可切换账号：" + " / ".join(str(x) for x in avail[:8])) if avail else ""
            emit({"ok": False, "noSavedSession": True, "available": avail,
                  "detail": f"该账号不在 GitHub 浏览器已登录会话中，需通过登录页登录一次以加入可切换会话{hint}"})
        except Exception as e:
            emit({"ok": False, "noSavedSession": True,
                  "detail": f"账号切换器调用失败：{type(e).__name__}"}, 1)

    if not otp_only and (not username or not password):
        emit({"ok": False, "detail": "该账号未保存密码，请先在 GitHub 设置里填写账号密码"}, 1)

    # —— 一键登录：自动确保登录页已打开，填入账号密码 / 提交 / 探测真实用户名回传供绑定 ——
    try:
        page = ensure_login_page(port)
        if not page or not page.get("webSocketDebuggerUrl"):
            emit({"ok": False, "detail": "无法打开 GitHub 登录页，请检查浏览器出口代理"}, 1)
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
        if result.get("ok") is False:
            emit(result, 1)
        # 探测真实 GitHub 用户名，供后端绑定到该账号记录；
        # 必须等页面离开登录页且读数稳定，否则会把旧会话用户名错绑到新账号
        real_user = ""
        if submit:
            real_user = wait_stable_user(cdp)
        out = {"ok": True, "detail": str(result.get("detail") or "已完成")}
        if real_user:
            out["user"] = real_user
        emit(out, 0)
    except Exception as e:
        # 只回传错误类别，绝不拼接 stdin 凭据
        emit({"ok": False, "detail": f"一键填入失败：{type(e).__name__}"}, 1)


if __name__ == "__main__":
    main()
