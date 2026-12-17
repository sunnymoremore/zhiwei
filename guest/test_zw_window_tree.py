#!/usr/bin/env python3
"""zw_window_tree.walk 的单测：验证装饰性节点（filler/panel 等）不输出，
但其子树仍被保留。这是从 selkies Pelorus 借鉴的关键修复：微信 4.1.x
把有效控件挂在多层无名 filler 之下，跳过子树会丢掉整棵 AT 树。

运行：python3 -m unittest guest.test_zw_window_tree -v
"""

import importlib.util
import pathlib
import sys
import unittest


class FakeAccessible:
    def __init__(self, role, name, children=None):
        self._role = role
        self._name = name
        self._children = children or []

    def get_role_name(self):
        return self._role

    def get_name(self):
        return self._name

    def get_description(self):
        return ""

    def get_child_count(self):
        return len(self._children)

    def get_child_at_index(self, i):
        return self._children[i]

    def get_state_set(self):
        return []

    def get_component_iface(self):
        return None


def load_module():
    path = pathlib.Path(__file__).with_name("tree-probe.py")
    spec = importlib.util.spec_from_file_location("zw_window_tree", path)
    mod = importlib.util.module_from_spec(spec)
    sys.modules["zw_window_tree"] = mod
    spec.loader.exec_module(mod)
    return mod


class WalkTest(unittest.TestCase):
    def setUp(self):
        self.mod = load_module()

    def test_decorative_nodes_are_hidden_but_subtree_kept(self):
        """无名 filler 下挂有名按钮：按钮必须出现在输出里。"""
        root = FakeAccessible(
            "frame",
            "微信",
            [
                FakeAccessible(
                    "filler",
                    "",
                    [
                        FakeAccessible("filler", "", [FakeAccessible("push button", "发送")]),
                    ],
                )
            ],
        )
        out = self.mod.walk(root, 0, [0], 12)
        self.assertEqual(len(out), 1)
        self.assertEqual(out[0]["role"], "push button")
        self.assertEqual(out[0]["name"], "发送")

    def test_named_decorative_node_kept_with_subtree(self):
        """有名字的容器节点照常输出，子节点挂在其 children 下。"""
        root = FakeAccessible(
            "frame",
            "微信",
            [
                FakeAccessible(
                    "panel",
                    "会话列表",
                    [FakeAccessible("list item", "小宝贝")],
                )
            ],
        )
        out = self.mod.walk(root, 0, [0], 12)
        self.assertEqual(len(out), 1)
        self.assertEqual(out[0]["role"], "panel")
        self.assertEqual(out[0]["name"], "会话列表")
        self.assertEqual(out[0]["children"][0]["name"], "小宝贝")

    def test_real_wechat_shape_finds_input_and_session_list(self):
        """模拟微信真实树：多层 filler 下的输入框与会话列表都能被读到。"""
        root = FakeAccessible(
            "frame",
            "微信",
            [
                FakeAccessible(
                    "filler",
                    "",
                    [
                        FakeAccessible(
                            "layered pane",
                            "",
                            [
                                FakeAccessible("text", "小宝贝", ["editable"]),
                                FakeAccessible("push button", "发送"),
                                FakeAccessible("list item", "幸福一家人"),
                            ],
                        )
                    ],
                )
            ],
        )
        out = self.mod.walk(root, 0, [0], 12)

        def collect(ns):
            for n in ns:
                yield n["name"]
                yield from collect(n.get("children", []))

        names = list(collect(out))
        self.assertIn("小宝贝", names)
        self.assertIn("发送", names)
        self.assertIn("幸福一家人", names)

    def test_depth_cap_still_respected(self):
        root = FakeAccessible(
            "filler",
            "",
            [FakeAccessible("filler", "", [FakeAccessible("push button", "深按钮")])],
        )
        # depth_cap=0：第一层子节点读取后递归即停，深按钮不应出现
        out = self.mod.walk(root, 0, [0], 0)
        names = [n["name"] for n in out]
        self.assertNotIn("深按钮", names)


if __name__ == "__main__":
    unittest.main()
