#!/usr/bin/env python3
"""Alt+Tab order of glaze-snap. Run: python3 tests/glaze_snap_test.py"""
import importlib.machinery
import importlib.util
import pathlib
import unittest

PATH = pathlib.Path(__file__).parent.parent / "packaging/taocilinux/bin/glaze-snap"
LOADER = importlib.machinery.SourceFileLoader("glaze_snap", str(PATH))
snap = importlib.util.module_from_spec(importlib.util.spec_from_loader("glaze_snap", LOADER))
LOADER.exec_module(snap)


class Cycle(unittest.TestCase):
    def press(self, windows, focused, saved, now, step=1):
        return snap.cycle_target(windows, focused, saved, now, step)

    def test_one_press_goes_to_the_last_used_window(self):
        self.assertEqual(self.press([3, 1, 2], 3, None, 10)[0], 1)

    def test_quick_presses_reach_every_window(self):
        windows, focused, saved, seen = [3, 1, 2], 3, None, []
        for i in range(3):
            focused, saved = self.press(windows, focused, saved, 10 + i * 0.3)
            windows.insert(0, windows.pop(windows.index(focused)))  # Sway reorders on focus
            seen.append(focused)
        self.assertEqual(seen, [1, 2, 3])

    def test_a_late_press_starts_again(self):
        _, saved = self.press([3, 1, 2], 3, None, 10)
        self.assertEqual(self.press([1, 3, 2], 1, saved, 12)[0], 3)

    def test_backwards(self):
        self.assertEqual(self.press([3, 1, 2], 3, None, 10, -1)[0], 2)

    def test_from_the_desktop_and_with_nothing_open(self):
        self.assertEqual(self.press([3, 1], 99, None, 10)[0], 3)
        self.assertEqual(self.press([], 99, None, 10), (None, None))

    def test_order_comes_from_sway(self):
        ws = {"type": "workspace", "focus": [7, 5], "nodes": [], "floating_nodes": [
            {"id": 5, "app_id": "a"}, {"id": 7, "app_id": "b"}]}
        self.assertEqual(snap.recent(ws), [7, 5])


if __name__ == "__main__":
    unittest.main()
