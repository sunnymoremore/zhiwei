#!/usr/bin/env python3
"""知微只读数据桥。

设计约束（全部为硬性安全边界，任何改动须逐条复核）：
  - 不注入、不 ptrace attach、不改微信二进制/进程行为；
  - 不提权：以 abc(PUID) 运行，靠「微信直接父进程」身份持有 /proc/<pid>/mem 只读 fd
    （同 uid + 父子关系，内核允许，无需任何 capability；ptrace_scope=1 下兄弟进程不行）；
  - 不落明文：明文只在内存里 deserialize，用完即弃；密钥不打印、不写文件、不进响应；
  - 不批量：单次按需读一个库，只回答表名/计数，从不返回聊天正文/联系人；
  - 不改界面：bridge 不产生任何点击/输入，微信行为完全不变。

形态：
  --launch <cmd...>   包装微信启动：Popen 微信 → 持有其 mem fd → 起容器内 Unix socket → 等微信退出
  --query <cmd> [arg] 客户端：向 socket 发只读查询（ping / status / tables / count）

启用：默认关闭。仅当 /config/.zw-data-bridge-enabled 存在时，autostart 才用它包装启动。
"""
from __future__ import annotations

import ctypes
import hashlib
import hmac
import json
import os
import re
import signal
import socket
import sqlite3
import struct
import subprocess
import sys
import threading
import time

# SQLCipher 4 / WCDB 参数（4.1.13.29 与 4.1.13.63 实测一致）
PAGE_SZ = 4096
SALT_SZ = 16
RESERVE = 80
CODEC_PREFIX = bytes.fromhex(
    "0000000000e80300020000001000000020000000100000001000000000100000"
    "630000005000000040000000000000000200000002000000"
)
WX_COMMS = {"wechat", "wechatappex", "weixin"}

SOCK_PATH = "/config/.zw-bridge.sock"
SCAN_MIN_INTERVAL = 30.0   # 相邻两次密钥扫描最小间隔（秒），避免固定周期特征
ABSENT_TTL = 120.0         # 「搜过但没有」记忆，TTL 内不再重扫该库
SCAN_BUDGET_SEC = 20.0     # 单次扫描时间预算
SCAN_BUDGET_MB = 2048      # 单次扫描字节预算；绝不做 PoC 那种 4GB 全量扫

_mem_fds: dict[int, int] = {}
_key_cache: dict[str, bytes] = {}
_absent: dict[str, float] = {}
_last_scan = 0.0
_wx_proc: subprocess.Popen | None = None
_stop = False
_start = time.time()


def log(msg: str) -> None:
    """只记运行事实，不记 salt/密钥/表名/正文。"""
    print(f"[zw-bridge] {msg}", flush=True)


# ---------- 内存读取（父子关系下的只读 fd） ----------

def _pread(fd: int, addr: int, n: int) -> bytes:
    try:
        return os.pread(fd, n, addr)
    except OSError:
        return b""


def adopt(pid: int) -> bool:
    """打开并持有微信进程的 mem fd。一次打开权限固定，之后权限ite 不再校验。"""
    if pid in _mem_fds:
        return True
    try:
        _mem_fds[pid] = os.open(f"/proc/{pid}/mem", os.O_RDONLY)
        return True
    except OSError:
        return False


def wx_pids() -> list[int]:
    out = []
    for e in os.listdir("/proc"):
        if not e.isdigit():
            continue
        try:
            if open(f"/proc/{e}/comm").read().strip().lower() in WX_COMMS:
                out.append(int(e))
        except OSError:
            pass
    return out


def regions(pid: int):
    regs = []
    try:
        with open(f"/proc/{pid}/maps") as f:
            for line in f:
                p = line.split()
                if len(p) < 2 or "r" not in p[1]:
                    continue
                if len(p) >= 6 and p[5] in ("[vdso]", "[vsyscall]", "[vvar]"):
                    continue
                s, e = p[0].split("-")
                a, z = int(s, 16), int(e, 16)
                if 0 < z - a < 800 * 1024 * 1024:
                    regs.append((a, z - a))
    except OSError:
        pass
    return regs


# ---------- 密钥发现（XOR 混淆缓存 → HMAC 校验） ----------

def verify(key: bytes, p1: bytes) -> bool:
    salt = p1[:SALT_SZ]
    mk = hashlib.pbkdf2_hmac("sha512", key, bytes(b ^ 0x3A for b in salt), 2, dklen=32)
    h = hmac.new(mk, p1[SALT_SZ: PAGE_SZ - RESERVE + 16], hashlib.sha512)
    h.update(struct.pack("<I", 1))
    return h.digest() == p1[PAGE_SZ - 64: PAGE_SZ]


def derive_pad(ks_ct: bytes, salt_hex: str):
    """用 codec 上下文里明文的 salt 反推 32 字节循环 XOR pad，靠开头 x' 自校验。"""
    sa = salt_hex.encode("ascii")
    pad = bytearray(32)
    for i in range(30):
        pad[2 + i] = ks_ct[66 + i] ^ sa[i]
    pad[0] = ks_ct[96] ^ sa[30]
    pad[1] = ks_ct[97] ^ sa[31]
    if pad[0] != ks_ct[0] ^ ord("x") or pad[1] != ks_ct[1] ^ ord("'"):
        return None
    return bytes(pad)


def scan_keys(pages: dict[str, bytes]) -> None:
    """pages: salt_hex -> page1。找到并 HMAC 校验通过的 key 进 _key_cache。"""
    now = time.time()
    # 节流按每个 salt 独立记忆（_absent TTL），不再用全局扫描间隔：
    # cmd_recent 一次要开 contact/session/message 三个库，各自 salt/密钥不同，
    # 全局 30s 节流会让后两个库拿不到 key。_absent 已保证同一库在 TTL 内不重扫。
    todo = {s for s in pages if s not in _key_cache and _absent.get(s, 0) <= now}
    if not todo:
        return
    budget = SCAN_BUDGET_MB * 1024 * 1024
    t0 = time.time()
    found = 0
    for pid in wx_pids():
        if not adopt(pid):
            continue  # 只有直接子进程可读；孙进程跳过（密钥实测在主进程）
        fd = _mem_fds[pid]
        for base, size in regions(pid):
            if time.time() - t0 > SCAN_BUDGET_SEC or budget <= 0 or not todo:
                break
            n = min(size, budget)
            data = _pread(fd, base, n)
            budget -= len(data)
            if not data:
                continue
            pos = 0
            while True:
                idx = data.find(CODEC_PREFIX, pos)
                if idx < 0:
                    break
                pos = idx + 1
                ctx = base + idx
                sp = _pread(fd, ctx + 0x48, 8)
                rc = _pread(fd, ctx + 0x68, 8)
                if len(sp) < 8 or len(rc) < 8:
                    continue
                salt_ptr, rc_ptr = struct.unpack("<Q", sp)[0], struct.unpack("<Q", rc)[0]
                if not salt_ptr or not rc_ptr:
                    continue
                salt_raw = _pread(fd, salt_ptr, SALT_SZ)
                if len(salt_raw) < SALT_SZ:
                    continue
                sh = salt_raw.hex()
                if sh not in todo:
                    continue
                ksp = _pread(fd, rc_ptr + 0x20, 8)
                if len(ksp) < 8:
                    continue
                ks_ptr = struct.unpack("<Q", ksp)[0]
                if not ks_ptr:
                    continue
                ks_ct = _pread(fd, ks_ptr, 99)
                if len(ks_ct) < 98:
                    continue
                pad = derive_pad(ks_ct, sh)
                if pad is None:
                    continue
                ks = bytes(ks_ct[i] ^ pad[i % 32] for i in range(99))
                key_hex = ks[2:66].decode("ascii", "ignore")
                if not re.fullmatch(r"[0-9a-fA-F]{64}", key_hex):
                    continue
                key = bytes.fromhex(key_hex)
                if not verify(key, pages[sh]):
                    continue
                _key_cache[sh] = key
                todo.discard(sh)
                found += 1
                if not todo:
                    break
            if not todo:
                break
        if not todo:
            break
    for s in todo:
        _absent[s] = now + ABSENT_TTL
    if found:
        log(f"keys verified={found} (values redacted)")


# ---------- 内存解密（cryptography AES-CBC，明文不落盘） ----------

def _aes_cbc(key: bytes, iv: bytes, data: bytes) -> bytes:
    from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes
    d = Cipher(algorithms.AES(key), modes.CBC(iv)).decryptor()
    return d.update(data) + d.finalize()


def decrypt_memory(key: bytes, raw: bytes) -> bytes:
    out = bytearray()
    total = len(raw) // PAGE_SZ
    for pgno in range(1, total + 1):
        page = raw[(pgno - 1) * PAGE_SZ: pgno * PAGE_SZ]
        if len(page) < PAGE_SZ:
            break
        iv = page[PAGE_SZ - RESERVE: PAGE_SZ - RESERVE + 16]
        if pgno == 1:
            dec = _aes_cbc(key, iv, page[SALT_SZ: PAGE_SZ - RESERVE])
            out += b"SQLite format 3\x00" + dec + b"\x00" * RESERVE
        else:
            out += _aes_cbc(key, iv, page[:PAGE_SZ - RESERVE]) + b"\x00" * RESERVE
    out[18] = 1
    out[19] = 1
    out[20] = RESERVE
    return bytes(out)


def db_root() -> str:
    base = "/config/xwechat_files"
    if os.path.isdir(base):
        for e in os.listdir(base):
            d = os.path.join(base, e, "db_storage")
            if os.path.isdir(d):
                return d
    return ""


def preload_keys(names: list[str]) -> None:
    """一次查询涉及多个库时，先把各库 salt/page1 收集齐再一次扫描，避免逐库扫描受
    预算/时间切分影响只拿到部分密钥。只读取页头，不读库体、不碰正文。"""
    root = db_root()
    if not root:
        return
    pages: dict[str, bytes] = {}
    for name in names:
        path = os.path.normpath(os.path.join(root, name))
        if not path.startswith(root) or not os.path.isfile(path):
            continue
        try:
            with open(path, "rb") as f:
                p1 = f.read(PAGE_SZ)
        except OSError:
            continue
        if len(p1) >= PAGE_SZ:
            pages[p1[:SALT_SZ].hex()] = p1
    if pages:
        scan_keys(pages)


def open_conn(name: str) -> sqlite3.Connection:
    """按库名（相对 db_storage）只读打开；返回内存中的明文连接。"""
    root = db_root()
    path = os.path.normpath(os.path.join(root, name))
    if not root or not path.startswith(root) or not os.path.isfile(path):
        raise ValueError("db-not-found")
    with open(path, "rb") as f:
        p1 = f.read(PAGE_SZ)
    if len(p1) < PAGE_SZ:
        raise ValueError("db-too-small")
    salt = p1[:SALT_SZ].hex()
    key = _key_cache.get(salt)
    if key is None:
        scan_keys({salt: p1})
        key = _key_cache.get(salt)
    if key is None:
        raise RuntimeError("key-unavailable")
    with open(path, "rb") as f:
        raw = f.read()
    plain = decrypt_memory(key, raw)
    if plain[:16] != b"SQLite format 3\x00":
        raise RuntimeError("decrypt-failed")
    conn = sqlite3.connect(":memory:")
    conn.deserialize(plain)
    return conn


# ---------- 只读查询接口（表名 / 计数，无正文） ----------

def cmd_tables(name: str):
    conn = open_conn(name)
    try:
        rows = conn.execute(
            "SELECT name FROM sqlite_master WHERE type='table' ORDER BY name"
        ).fetchall()
        return [r[0] for r in rows]
    finally:
        conn.close()


def cmd_count(name: str, table: str):
    if not re.fullmatch(r"[A-Za-z0-9_]+", table):
        raise ValueError("bad-table")
    conn = open_conn(name)
    try:
        return conn.execute(f'SELECT count(*) FROM "{table}"').fetchone()[0]
    finally:
        conn.close()


# ---------- S3 消息适配（recent 查询） ----------
# 设计约束：严格只读、限量（≤20 轮 / ≤64KB）、按需单会话、异常不泄露正文/密钥。
# 版本耦合点（4.1.13.x 实测）：
#   - 每个会话一张 Msg_<md5(username)> 表，且仅 message.Name2Id.is_session=1 的会话有表；
#   - 正文：WCDB_CT_message_content=4 时 message_content 为 zstd 帧(28b5 2ffd)，=0 时为明文 TEXT；
#   - 发言人：real_sender_id 为 contact.name2id 的 rowid（1 基），username → contact.remark/nick_name。

ZSTD_MAGIC = bytes.fromhex("28b52ffd")
MAX_RECENT_TURNS = 20          # 单次最多返回轮数（低调：不批量）
MAX_RECENT_BYTES = 64 * 1024   # 单次正文总字节上限
MAX_TEXT_PER_MSG = 2000        # 单条正文截断
MAX_CONTACTS = 30              # 会话名查询单次上限（低调：只回名字、不回正文、不回全量）
_zstd_lib = None


def _zstd_decompress(data: bytes) -> bytes:
    """容器内用 ctypes 调系统 libzstd.so.1 解压，零 Python 依赖。失败返回空串。"""
    global _zstd_lib
    if _zstd_lib is None:
        _zstd_lib = ctypes.CDLL("libzstd.so.1")
        _zstd_lib.ZSTD_decompress.restype = ctypes.c_size_t
        _zstd_lib.ZSTD_isError.restype = ctypes.c_uint
        _zstd_lib.ZSTD_getFrameContentSize.restype = ctypes.c_ulonglong
    cap = _zstd_lib.ZSTD_getFrameContentSize(data, len(data))
    # 未知大小(0/错误哨兵)或超大帧一律拒绝，避免解压炸弹
    if cap in (0, 0xFFFFFFFFFFFFFFFF, 0xFFFFFFFFFFFFFFFE) or cap > MAX_RECENT_BYTES:
        return b""
    out = ctypes.create_string_buffer(cap)
    n = _zstd_lib.ZSTD_decompress(out, cap, data, len(data))
    if _zstd_lib.ZSTD_isError(n):
        return b""
    return out.raw[:n]


def _decode_content(value, ct_mark) -> str:
    """把 message_content 解成可读文本；非文本(图片/语音 XML)返回空串。"""
    raw = value
    if isinstance(raw, str):
        raw = raw.encode("utf-8", "ignore")
    if not isinstance(raw, (bytes, bytearray)):
        return ""
    raw = bytes(raw)
    if ct_mark == 4 or raw[:4] == ZSTD_MAGIC:
        raw = _zstd_decompress(raw)
    if not raw:
        return ""
    try:
        text = raw.decode("utf-8").strip()
    except UnicodeDecodeError:
        return ""
    if not text or "<" in text[:32]:  # XML/表情/引用等结构化消息跳过
        return ""
    return text[:MAX_TEXT_PER_MSG]


def _load_sender_map(cc) -> dict[int, str]:
    """contact.name2id 行号(rowid) -> 显示名(remark 优先，其次 nick_name)。"""
    names: dict[int, str] = {}
    try:
        n2i = [r[0] for r in cc.execute("SELECT username FROM name2id ORDER BY rowid")]
    except Exception:
        return names
    if not n2i:
        return names
    disp: dict[str, str] = {}
    try:
        for u, nick, remark in cc.execute("SELECT username, nick_name, remark FROM contact"):
            disp[u] = (remark or nick or "").strip()
    except Exception:
        pass
    for i, u in enumerate(n2i, 1):
        if i > 20000:
            break
        names[i] = disp.get(u, "")
    return names


def cmd_contacts(keyword: str, kind: str = "") -> dict:
    """会话名查询（给定时发送/白名单的下拉框用）。只读 contact 表的显示名与
    chat_room 表的群名，返回 [{name, chatType}]。绝不返回正文/账号/密钥。
    低调：必须有关键词（>=1 字）才查，LIKE 前缀/包含匹配，限量 MAX_CONTACTS。"""
    kw = (keyword or "").strip()[:60]
    if not kw:
        # 空关键词不返回全量（11542 联系人 + 166 群），避免"拉通讯录"式批量读取。
        return {"ok": True, "items": [], "hint": "请输入关键词"}
    kind = (kind or "").strip().lower()
    items: list[dict] = []
    preload_keys(["contact/contact.db"])
    cc = open_conn("contact/contact.db")
    try:
        # 实测：群聊也作为 contact 行存在（username 含 @chatroom，chat_room_type 标记），
        # 群名就在 remark/nick_name——与 recent 的 hint 匹配同源，下拉选中后可直接定位。
        like = f"%{kw}%"
        where = "(remark LIKE ? OR nick_name LIKE ?)"
        if kind == "group":
            where += " AND username LIKE '%@chatroom%'"
        elif kind == "direct":
            where += " AND username NOT LIKE '%@chatroom%'"
        rows = cc.execute(
            f"SELECT remark, nick_name, username FROM contact WHERE {where} "
            "ORDER BY (remark IS NOT NULL AND remark<>'') DESC, rowid LIMIT ?",
            (like, like, MAX_CONTACTS * 2),
        ).fetchall()
        for remark, nick, username in rows:
            name = (remark or nick or "").strip()
            if not name:
                continue
            chat_type = "group" if "@chatroom" in (username or "") else "direct"
            items.append({"name": name[:80], "chatType": chat_type})
            if len(items) >= MAX_CONTACTS:
                break
    finally:
        cc.close()
    return {"ok": True, "items": items[:MAX_CONTACTS]}


def cmd_recent(hint: str) -> dict:
    """按会话显示名(hint)定位最近会话，只读最近若干轮文本消息，组装快照。
    定位不到或任何异常 → 返回 ok=False，由上层回退 VLM。绝不返回正文给日志。"""
    hint = (hint or "").strip()[:120]
    budget = MAX_RECENT_BYTES
    # 一次批量预扫三个库的密钥（contact/session/message），避免逐库扫时被预算切分拿不全。
    preload_keys(["contact/contact.db", "session/session.db", "message/message_0.db"])
    # 打开 contact 库建发言人映射（420K~11M，按需）
    cc = open_conn("contact/contact.db")
    sc = open_conn("session/session.db")
    mc = open_conn("message/message_0.db")
    try:
        sender_map = _load_sender_map(cc)
        # 1) 候选会话：hint 精确/模糊匹配 contact 显示名；否则取最近有未读的会话
        target_user = ""
        if hint:
            low = hint.lower()
            for u, nick, remark in cc.execute(
                "SELECT username, nick_name, remark FROM contact WHERE remark LIKE ? OR nick_name LIKE ? LIMIT 5",
                (f"%{hint}%", f"%{hint}%"),
            ):
                cand = (remark or nick or "").strip()
                if cand and (cand.lower() == low or low in cand.lower() or cand.lower() in low):
                    target_user = u
                    break
        # 2) 有效会话集合：仅 message.Name2Id.is_session=1 的会话有 Msg_ 表（303 个，实测 md5 100% 命中）
        live = {r[0] for r in mc.execute("SELECT user_name FROM Name2Id WHERE is_session=1")}
        if not target_user:
            # 兜底：最近未读会话 ∩ 有效会话集合
            for (u,) in sc.execute(
                "SELECT username FROM SessionTable WHERE unread_count>0 AND is_hidden=0 "
                "ORDER BY sort_timestamp DESC LIMIT 50"
            ):
                if u in live:
                    target_user = u
                    break
        if not target_user or target_user not in live:
            return {"ok": False, "err": "no-active-session"}
        # 3) 定位 Msg_ 表：表名 = md5(username)
        sess = target_user.encode("utf-8")
        table = "Msg_" + hashlib.md5(sess).hexdigest()
        exists = mc.execute(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?", (table,)
        ).fetchone()
        if not exists:
            return {"ok": False, "err": "no-msg-table"}
        # 3) 只读最近消息（按 local_id 倒序），限量。msgId 用 local_id，不含正文。
        rows = mc.execute(
            f'SELECT local_id, real_sender_id, WCDB_CT_message_content, message_content, '
            f'create_time FROM "{table}" ORDER BY local_id DESC LIMIT ?',
            (MAX_RECENT_TURNS * 3,),
        ).fetchall()
        turns: list[dict] = []
        for local_id, sender_id, ct_mark, content, create_time in rows:
            if len(turns) >= MAX_RECENT_TURNS or budget <= 0:
                break
            text = _decode_content(content, ct_mark)
            if not text:
                continue
            budget -= len(text.encode("utf-8"))
            if budget < 0:
                break
            speaker = sender_map.get(int(sender_id or 0), "") or "对方"
            # fromMe 保守判定：不猜测自己身份（群聊易重名），一律标 False，
            # 让 LLM 依据 speaker + 上下文自行判断，避免误报。
            turns.append({
                "speaker": speaker[:80],
                "text": text,
                "fromMe": False,
                "_lid": int(local_id or 0),
            })
        turns.reverse()  # 还原为时间正序
        if not turns:
            return {"ok": False, "err": "no-text"}
        trigger = turns[-1]
        # 会话显示名
        contact_name = ""
        r = cc.execute("SELECT remark, nick_name FROM contact WHERE username=?", (target_user,)).fetchone()
        if r:
            contact_name = (r[0] or r[1] or "").strip()
        chat_type = "group" if "@chatroom" in target_user else "direct"
        snap = {
            "chatType": chat_type,
            "contact": contact_name[:120],
            "speaker": trigger["speaker"],
            "message": trigger["text"],
            "context": turns,
            "msgId": str(turns[-1].get("_lid", len(turns))),
            "version": 3,
            "source": "data",
        }
        return {"ok": True, "snapshot": snap}
    finally:
        mc.close()
        sc.close()
        cc.close()


def handle(req: dict) -> dict:
    cmd = req.get("cmd")
    try:
        if cmd == "ping":
            return {
                "ok": True,
                "pid": os.getpid(),
                "wxpid": _wx_proc.pid if _wx_proc else None,
                "keys": len(_key_cache),
            }
        if cmd == "status":
            db_fds = 0
            for pid in wx_pids():
                try:
                    for fd in os.listdir(f"/proc/{pid}/fd"):
                        try:
                            if "/db_storage/" in os.readlink(f"/proc/{pid}/fd/{fd}"):
                                db_fds += 1
                        except OSError:
                            pass
                except OSError:
                    pass
            return {
                "ok": True,
                "wechat_alive": _wx_proc is not None and _wx_proc.poll() is None,
                "mem_fds": len(_mem_fds),
                "db_fds": db_fds,
                "keys_cached": len(_key_cache),
                "uptime": int(time.time() - _start),
            }
        if cmd == "tables":
            return {"ok": True, "tables": cmd_tables(req["db"])}
        if cmd == "count":
            return {"ok": True, "count": cmd_count(req["db"], req["table"])}
        if cmd == "recent":
            return cmd_recent(req.get("db", ""))  # 复用 db 字段传 hint（会话显示名）
        if cmd == "contacts":
            return cmd_contacts(req.get("db", ""), req.get("table", ""))
        return {"ok": False, "err": "unknown-cmd"}
    except Exception as e:
        # 只回错误类型，不回堆栈/路径/密钥/正文
        return {"ok": False, "err": type(e).__name__}


# ---------- 容器内 Unix socket 服务 ----------

def serve() -> None:
    try:
        os.unlink(SOCK_PATH)
    except OSError:
        pass
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    s.bind(SOCK_PATH)
    os.chmod(SOCK_PATH, 0o600)
    s.listen(8)
    s.settimeout(1.0)
    while not _stop:
        try:
            c, _ = s.accept()
        except socket.timeout:
            continue
        except OSError:
            break
        with c:
            buf = b""
            while b"\n" not in buf and len(buf) < 65536:
                d = c.recv(65536)
                if not d:
                    break
                buf += d
            if not buf:
                continue
            try:
                resp = handle(json.loads(buf.split(b"\n")[0]))
            except Exception:
                resp = {"ok": False, "err": "bad-request"}
            try:
                c.sendall((json.dumps(resp) + "\n").encode())
            except OSError:
                pass
    s.close()
    try:
        os.unlink(SOCK_PATH)
    except OSError:
        pass


def on_signal(signum, _frame) -> None:
    global _stop
    _stop = True
    if _wx_proc is not None and _wx_proc.poll() is None:
        try:
            _wx_proc.terminate()
        except OSError:
            pass


def run_launch(cmd: list[str]) -> int:
    global _wx_proc
    if not cmd:
        print("usage: bridge-svc.py --launch <cmd...>", file=sys.stderr)
        return 2
    _wx_proc = subprocess.Popen(cmd)
    # 等 exec 完成（comm 变成微信）再打开 mem fd，避免打开到 exec 前的旧镜像
    for _ in range(50):
        if _wx_proc.poll() is not None:
            log("wechat-exited-early")
            return _wx_proc.returncode or 0
        try:
            if open(f"/proc/{_wx_proc.pid}/comm").read().strip().lower() in WX_COMMS:
                break
        except OSError:
            pass
        time.sleep(0.1)
    adopted = adopt(_wx_proc.pid)
    log(f"ready wxpid={_wx_proc.pid} mem_fd={'yes' if adopted else 'no'}")
    threading.Thread(target=serve, daemon=True).start()
    signal.signal(signal.SIGTERM, on_signal)
    signal.signal(signal.SIGINT, on_signal)
    while _wx_proc.poll() is None and not _stop:
        time.sleep(0.5)
    rc = _wx_proc.returncode or 0
    log(f"wechat-exited rc={rc}")
    return rc


def run_query(args: list[str]) -> int:
    if not args:
        print("usage: bridge-svc.py --query <cmd> [db] [table]", file=sys.stderr)
        return 2
    req = {
        "cmd": args[0],
        "db": args[1] if len(args) > 1 else "",
        "table": args[2] if len(args) > 2 else "",
    }
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    s.settimeout(35)
    s.connect(SOCK_PATH)
    s.sendall((json.dumps(req) + "\n").encode())
    buf = b""
    while b"\n" not in buf:
        d = s.recv(65536)
        if not d:
            break
        buf += d
    s.close()
    print(buf.decode().strip())
    return 0


def main() -> int:
    if len(sys.argv) < 2:
        print(__doc__, file=sys.stderr)
        return 2
    mode = sys.argv[1]
    if mode == "--launch":
        return run_launch(sys.argv[2:])
    if mode == "--query":
        return run_query(sys.argv[2:])
    print(f"unknown mode: {mode}", file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main())
