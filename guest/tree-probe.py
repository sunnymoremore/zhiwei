#!/usr/bin/env python3
"""AT-SPI2 控件树只读探针。

容器内通过 docker exec 调用，输出结构化 JSON 到 stdout：
  {"ok": true, "apps": [{"name":..,"role":..,"windows":[...]}], "stats": {...}}
失败/读不到时输出 {"ok": false, "reason": "..."} 且**退出码非 0**，
调用方据此优雅回退到现有截图链路，不阻塞主流程。

只读保证：只调用 AT-SPI 的 getter（get_name/get_role_name/get_extents 等），
不触碰任何 action / set_* 接口，不改控件状态、不点击、不输入。
"""

import glob
import json
import os
import subprocess
import sys

# 限制遍历规模：控件树可能很大（Chromium 内核尤其），设总量与深度上限防止卡死。
MAX_NODES = 400
MAX_DEPTH = 12
MAX_TEXT = 200
# 输出中跳过的角色：纯装饰/容器节点，保留它们会淹没有效信息。
SKIP_ROLES = {"filler", "separator", "scroll-bar", "panel", "unknown"}


def emit(obj, code=0):
    sys.stdout.write(json.dumps(obj, ensure_ascii=False))
    sys.stdout.write("\n")
    sys.exit(code)


def no_core_dumps():
    """dbind 在总线不可达时会 g_error() 直接 abort（不是可捕获的异常），
    把 core 上限压到 0，避免往容器磁盘里写 core 文件。"""
    try:
        import resource

        resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    except Exception:
        pass


def discover_bus_address():
    """docker exec 不继承桌面会话环境，自行发现 session bus 地址。
    优先：调用方显式传入 > /tmp/zw-session-bus-addr 记录 > 按 socket 时间取最新的 /tmp/dbus-*。
    返回 None 表示找不到候选。"""
    if os.environ.get("DBUS_SESSION_BUS_ADDRESS"):
        return os.environ["DBUS_SESSION_BUS_ADDRESS"]
    recorded = ""
    try:
        with open("/tmp/zw-session-bus-addr") as fh:
            recorded = fh.read().strip()
    except Exception:
        pass
    if recorded:
        return recorded
    socks = sorted(glob.glob("/tmp/dbus-*"), key=os.path.getmtime, reverse=True)
    if socks:
        return "unix:path=" + socks[0]
    return None


def bus_reachable(address):
    """连不上总线的环境下调用 Atspi.get_desktop 会触发 dbind 致命 abort（core dump），
    先用 dbus-send 探测可达性，不可达就干净退出。
    注意 dbus-send 只有 --bus=ADDR / --peer=ADDR / --session / --system，没有 --address。"""
    try:
        r = subprocess.run(
            ["dbus-send", "--bus=" + address, "--print-reply", "--dest=org.freedesktop.DBus", "/", "org.freedesktop.DBus.ListNames"],
            capture_output=True,
            timeout=5,
        )
        return r.returncode == 0
    except Exception:
        return False


def txt(value, limit=MAX_TEXT):
    if value is None:
        return ""
    try:
        s = str(value)
    except Exception:
        return ""
    return s[:limit]


def extents(acc):
    """取控件在屏幕上的精确边界 [x, y, w, h]；取不到返回 None。

    注意 get_extents(0) 返回的是 Atspi.Rect 对象（带 .x/.y/.width/.height），
    不是可解包的元组——早期版本按元组解包导致所有 bounds 恒为 None，
    使调用方「顶部候选」筛选永远落空。这里按对象字段取值。
    """
    try:
        comp = acc.get_component_iface()
        if comp is None:
            return None
        rect = comp.get_extents(0)  # 0 = CoordType.SCREEN
        x, y, w, h = rect.x, rect.y, rect.width, rect.height
        if w <= 0 or h <= 0:
            return None
        return [int(x), int(y), int(w), int(h)]
    except Exception:
        return None


def states(acc):
    """取出对读取有意义的几个状态位，供调用方判断控件是否可见/可用/聚焦。"""
    out = []
    try:
        ss = acc.get_state_set()
        if ss is None:
            return out
        for name in ("visible", "showing", "enabled", "sensitive", "focused", "selected", "editable"):
            try:
                st = getattr(__import__("gi.repository.Atspi", fromlist=["StateType"]).StateType, name.upper())
                if ss.contains(st):
                    out.append(name)
            except Exception:
                continue
    except Exception:
        pass
    return out


def walk(acc, depth, nodes, depth_cap):
    """深度优先遍历控件树，产出精简的可读节点列表。"""
    if nodes[0] >= MAX_NODES or depth > depth_cap:
        return []
    result = []
    try:
        count = acc.get_child_count()
    except Exception:
        return result
    for i in range(count):
        if nodes[0] >= MAX_NODES:
            break
        try:
            child = acc.get_child_at_index(i)
            if child is None:
                continue
            role = txt(child.get_role_name(), 40)
            name = txt(child.get_name())
            nodes[0] += 1
            # 无名称且属装饰性角色的节点不输出，但仍必须递归其子树：
            # 微信 4.1.x（Chromium/XWeb 内核）把会话列表、消息、输入框等
            # 有效控件都挂在多层无名 filler/panel 之下，跳过子树会丢掉整棵树。
            # 借鉴 selkies Pelorus atspi.rs：装饰节点纳入遍历但不进输出。
            hide = not name and role in SKIP_ROLES
            sub = walk(child, depth + 1, nodes, depth_cap)
            if hide:
                result.extend(sub)
                continue
            node = {
                "role": role,
                "name": name,
                "text": txt(child.get_description()),
                "states": states(child),
                "bounds": extents(child),
            }
            if sub:
                node["children"] = sub
            result.append(node)
        except Exception:
            # 单个节点读取失败不影响整棵树，跳过即可。
            continue
    return result


def main():
    no_core_dumps()
    address = discover_bus_address()
    if not address or not bus_reachable(address):
        # 干净退出（码 3）：调用方回退截图链路，绝不在无总线时硬连 get_desktop。
        emit({"ok": False, "reason": "会话总线不可达，AT-SPI 控件树不可用"}, 3)

    try:
        import gi

        gi.require_version("Atspi", "2.0")
        from gi.repository import Atspi
    except Exception as e:
        emit({"ok": False, "reason": "Atspi 不可用: %s: %s" % (type(e).__name__, str(e)[:200])}, 2)

    os.environ["DBUS_SESSION_BUS_ADDRESS"] = address

    try:
        desktop = Atspi.get_desktop(0)
        if desktop is None:
            emit({"ok": False, "reason": "无法获取 AT-SPI desktop（a11y bus 未启动？）"}, 3)
    except Exception as e:
        emit({"ok": False, "reason": "get_desktop 失败: %s: %s" % (type(e).__name__, str(e)[:200])}, 3)

    depth_cap = MAX_DEPTH
    try:
        depth_cap = max(1, min(MAX_DEPTH, int(os.environ.get("ZW_TREE_DEPTH", str(MAX_DEPTH)))))
    except Exception:
        pass

    nodes = [0]
    apps = []
    try:
        app_count = desktop.get_child_count()
        for i in range(app_count):
            if nodes[0] >= MAX_NODES:
                break
            try:
                app = desktop.get_child_at_index(i)
                if app is None:
                    continue
                name = txt(app.get_name(), 80)
                windows = walk(app, 1, nodes, depth_cap)
                apps.append({"name": name, "windows": windows})
            except Exception:
                continue
    except Exception as e:
        emit({"ok": False, "reason": "遍历应用失败: %s: %s" % (type(e).__name__, str(e)[:200])}, 4)

    emit(
        {
            "ok": True,
            "apps": apps,
            "stats": {"apps": len(apps), "nodes": nodes[0], "depth_cap": depth_cap},
        },
        0,
    )


if __name__ == "__main__":
    main()
